use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

pub(super) fn relative(path: &str) -> Result<&Path> {
    let p = Path::new(path);
    if path.len() > 1024
        || path.contains('\\')
        || path.chars().any(|c| c.is_control())
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
        || path.split('/').any(|s| {
            s.is_empty()
                || s == "."
                || s == ".."
                || s.len() > 255
                || s.starts_with(".pts-")
                || s.starts_with(".ltt-")
        })
    {
        return Err(Error::bad("Unsafe diary path"));
    }
    Ok(p)
}

fn ancestors(path: &Path) -> impl Iterator<Item = &str> {
    path.ancestors()
        .skip(1)
        .filter_map(|p| p.to_str().filter(|s| !s.is_empty()))
}

pub(super) fn blocker(
    db: &Connection,
    id: &str,
    path: &str,
    deleted: bool,
) -> Result<Option<String>> {
    let path_buf = relative(path)?;
    let exact = db
        .query_row(
            "SELECT id FROM diary_assets WHERE path=?1 AND id<>?2",
            params![path, id],
            |r| r.get(0),
        )
        .optional()?;
    if exact.is_some() || deleted {
        return Ok(exact);
    }
    for ancestor in ancestors(path_buf) {
        let owner = db
            .query_row(
                "SELECT id FROM diary_assets WHERE path=?1 AND id<>?2 AND deleted=0",
                params![ancestor, id],
                |r| r.get(0),
            )
            .optional()?;
        if owner.is_some() {
            return Ok(owner);
        }
    }
    // '/' and '0' are adjacent in SQLite's binary collation.
    let descendant = db
        .query_row(
            "SELECT id FROM diary_assets WHERE path>=?1 AND path<?2 AND id<>?3 AND deleted=0 ORDER BY path LIMIT 1",
            params![format!("{path}/"), format!("{path}0"), id],
            |r| r.get(0),
        )
        .optional()?;
    if descendant.is_some() {
        return Ok(descendant);
    }
    let first = path.split('/').next().unwrap();
    if let Some(alias) = first.strip_suffix(".md").filter(|alias| *alias != id) {
        let owner = db
            .query_row(
                "SELECT a.id FROM diary_assets a JOIN diary_files f ON a.id=f.id
                 WHERE a.id=?1 AND a.deleted=0 AND f.deleted=0",
                [alias],
                |r| r.get(0),
            )
            .optional()?;
        return Ok(owner);
    }
    Ok(None)
}

pub(super) struct ActivePaths(BTreeMap<String, String>);

impl ActivePaths {
    pub(super) fn read(db: &Connection) -> Result<Self> {
        Ok(Self(
            db.prepare("SELECT path,id FROM diary_assets WHERE deleted=0")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?,
        ))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(path, id)| (path.as_str(), id.as_str()))
    }

    pub(super) fn blocked(&self) -> BTreeSet<&str> {
        let mut blocked = BTreeSet::new();
        for (path, id) in &self.0 {
            for ancestor in ancestors(Path::new(path)) {
                if let Some(other) = self.0.get(ancestor) {
                    blocked.extend([id.as_str(), other.as_str()]);
                }
            }
        }
        blocked
    }

    pub(super) fn owner(&self, path: &str) -> Option<&str> {
        self.0.get(path).map(String::as_str)
    }

    pub(super) fn under(&self, path: &str) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .range(format!("{path}/")..format!("{path}0"))
            .map(|(path, id)| (path.as_str(), id.as_str()))
    }

    pub(super) fn touches_blocked(&self, path: &str, blocked: &BTreeSet<&str>) -> bool {
        self.under(path).any(|(_, id)| blocked.contains(id))
            || Path::new(path)
                .ancestors()
                .filter_map(|p| p.to_str().and_then(|p| self.owner(p)))
                .any(|id| blocked.contains(id))
    }
}
