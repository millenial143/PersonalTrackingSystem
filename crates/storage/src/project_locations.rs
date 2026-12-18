//! Reconcile registered identities only. No recursive filesystem-wide discovery.
use super::*;

pub(super) fn folder_name(path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    Path::new(path).file_name()?.to_str().map(str::to_owned)
}

fn identifies(path: &Path, id: Uuid) -> bool {
    database::directory(path).is_ok()
        && path.canonicalize().is_ok_and(|canonical| canonical == path)
        && database::project_marker(path)
            .ok()
            .flatten()
            .is_some_and(|marker| marker.project_id == id)
}

impl SqlStore<'_> {
    pub(super) fn refresh_project_locations(&self) -> Result<()> {
        if self.conn.is_readonly("main").map_err(sql)? {
            return Ok(());
        }
        let personal = self.personal()?;
        let mut statement = self
            .conn
            .prepare("SELECT id,json,path FROM projects WHERE path!=''")
            .map_err(sql)?;
        let mut rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(sql)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(sql)?;
        drop(statement);
        // Parents before descendants: a renamed parent's path rebases known children.
        rows.sort_by_key(|(_, _, path)| Path::new(path).components().count());
        let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut current: Vec<PathBuf> = rows
            .iter()
            .map(|(_, _, path)| PathBuf::from(path))
            .collect();
        for (index, (id, raw, original)) in rows.into_iter().enumerate() {
            let id = Uuid::parse_str(&id).map_err(|_| {
                ApiError::new(ErrorCode::RecoveryRequired, "Некорректный ID проекта")
            })?;
            if id == personal {
                continue;
            }
            let old = PathBuf::from(&original);
            let mut selected = old.clone();
            if database::definitely_missing(&old).unwrap_or(false) {
                let mut candidates = HashSet::new();
                let mut roots = HashSet::new();
                if let Some(parent) = old.parent() {
                    roots.insert(parent.to_path_buf());
                }
                for (before, after) in &moves {
                    if let Ok(relative) = old.strip_prefix(before) {
                        let rebased = after.join(relative);
                        if identifies(&rebased, id) {
                            candidates.insert(rebased.clone());
                        }
                        if let Some(parent) = rebased.parent() {
                            roots.insert(parent.to_path_buf());
                        }
                    }
                }
                // A move into another registered project is discoverable too.
                roots.extend(current.iter().cloned());
                let mut examined = 0;
                let mut complete = true;
                for root in roots {
                    match fs::symlink_metadata(&root) {
                        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => (),
                        Ok(_) => continue,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(_) => {
                            complete = false;
                            continue;
                        }
                    }
                    let Ok(entries) = fs::read_dir(&root) else {
                        complete = false;
                        continue;
                    };
                    for entry in entries {
                        examined += 1;
                        if examined > 4096 {
                            complete = false;
                            break;
                        }
                        let Ok(entry) = entry else {
                            complete = false;
                            continue;
                        };
                        let path = entry.path();
                        if identifies(&path, id) {
                            candidates.insert(path);
                        }
                    }
                    if !complete {
                        break;
                    }
                }
                // Never guess if a copied marker is ambiguous or a scan was truncated.
                if complete && candidates.len() == 1 {
                    let candidate = candidates.into_iter().next().unwrap();
                    let taken: bool = self
                        .conn
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM projects WHERE path=?1 AND id!=?2)",
                            params![candidate.to_string_lossy(), id.to_string()],
                            |row| row.get(0),
                        )
                        .map_err(sql)?;
                    if !taken {
                        selected = candidate;
                    }
                }
            }
            let path = selected.to_string_lossy().into_owned();
            let mut project: Project = parse(&raw)?;
            if let Some(name) = folder_name(&path) {
                if project.name != name {
                    let previous = project.name.clone();
                    project.name = name;
                    if project.validate().is_ok() {
                        project.revision = project.revision.checked_add(1).ok_or_else(|| {
                            ApiError::new(ErrorCode::RecoveryRequired, "Исчерпана версия проекта")
                        })?;
                        project.updated_at = now();
                    } else {
                        project.name = previous;
                    }
                }
            }
            let encoded = encode(&project)?;
            if path != original || encoded != raw {
                self.conn
                    .execute(
                        "UPDATE projects SET path=?2,json=?3 WHERE id=?1",
                        params![id.to_string(), path, encoded],
                    )
                    .map_err(sql)?;
            }
            if selected != old {
                moves.push((old, selected.clone()));
            }
            current[index] = selected;
        }
        Ok(())
    }
}
