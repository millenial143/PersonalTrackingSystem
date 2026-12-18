//! Durable diary settings and blob-backed file manifest. SQLite is authoritative;
//! materialized user files are repaired from immutable blobs after interruption.
use crate::*;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Component, Path},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiaryType {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub append_date: bool,
    pub correct_prompt: String,
    pub themes_prompt: String,
    pub title_prompt: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub task_prompt: String,
    pub diary_types: Vec<DiaryType>,
}
pub fn defaults() -> Config {
    Config {
        schema_version: 2,
        task_prompt: include_str!("../processor/prompts/task.txt").into(),
        diary_types: [
            ("diary", "Дневник"),
            ("summary", "Конспект"),
            ("thought", "Мысль"),
            ("idea", "Идея"),
        ]
        .into_iter()
        .map(|(id, name)| DiaryType {
            id: id.into(),
            name: name.into(),
            enabled: true,
            append_date: id == "diary",
            correct_prompt: include_str!("../processor/prompts/correct.txt").into(),
            themes_prompt: include_str!("../processor/prompts/themes.txt").into(),
            title_prompt: include_str!("../processor/prompts/title.txt").into(),
        })
        .collect(),
    }
}
fn mkdir(path: &Path) -> Result<()> {
    if let Ok(m) = fs::symlink_metadata(path) {
        if m.file_type().is_symlink() {
            return Err(Error::bad("Unsafe directory"));
        }
        if !m.is_dir() {
            return Err(Error::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "IO_ERROR",
                "Directory is obstructed",
            ));
        }
    } else {
        fs::create_dir(path)?;
    }
    Ok(())
}
pub fn init(state: &State) -> Result<()> {
    for sub in ["asset_blobs", "processing"] {
        mkdir(&state.root.join(sub))?;
    }
    {
        let db = state.lock()?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS diary_theme_labels(id TEXT PRIMARY KEY,label TEXT NOT NULL); CREATE TABLE IF NOT EXISTS diary_asset_projection(id TEXT PRIMARY KEY); CREATE TABLE IF NOT EXISTS diary_asset_removals(path TEXT PRIMARY KEY); CREATE TABLE IF NOT EXISTS diary_assets(id TEXT PRIMARY KEY,path TEXT UNIQUE NOT NULL,revision INTEGER NOT NULL,sha256 TEXT NOT NULL,size INTEGER NOT NULL,kind TEXT NOT NULL,recording_id TEXT,deleted INTEGER NOT NULL,updated_at TEXT NOT NULL); CREATE TABLE IF NOT EXISTS diary_asset_versions(id TEXT NOT NULL,revision INTEGER NOT NULL,metadata TEXT NOT NULL,PRIMARY KEY(id,revision));")?;
        db.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES('processing_config',?1)",
            [serde_json::to_string(&defaults())?],
        )?;
    }
    migrate_config(state)?;
    {
        let mut db = state.lock()?;
        let tx = db.transaction()?;
        ensure_legacy(state, &tx)?;
        tx.commit()?;
    }
    state.lock()?.execute(
        "INSERT OR IGNORE INTO diary_asset_projection SELECT id FROM diary_assets",
        [],
    )?;
    mirror_config(state)?;
    let rows: Vec<(String, Option<String>)> = state
        .lock()?
        .prepare("SELECT id,transcript FROM recordings WHERE kind='diary'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (id, text) in rows {
        let path = state.root.join("audio").join(format!("{id}.mp3"));
        if path.exists() {
            source(
                state,
                &id,
                "Recordings",
                "mp3",
                &store::safe_read(&path, AUDIO_LIMIT)?,
            )?;
        }
        if let Some(text) = text {
            source(state, &id, "Texts", "txt", text.as_bytes())?;
        }
    }
    reconcile(state)
}
/// Keep the entire v1 configuration for recovery before replacing the old
/// JSON diary contracts. Task prompts and explicit type/date settings survive.
fn migrate_config(state: &State) -> Result<()> {
    let mut db = state.lock()?;
    let tx = db.transaction()?;
    let raw = store::meta(&tx, "processing_config")?
        .ok_or_else(|| Error::bad("Missing processing settings"))?;
    let mut value: Value = serde_json::from_str(&raw)?;
    if value["schema_version"] == 1 {
        tx.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES('processing_config_v1_backup',?1)",
            [&raw],
        )?;
        let types = value["diary_types"]
            .as_array_mut()
            .ok_or_else(|| Error::bad("Invalid old diary types"))?;
        for entry in types.iter_mut() {
            let object = entry
                .as_object_mut()
                .ok_or_else(|| Error::bad("Invalid old diary type"))?;
            object.remove("metadata_prompt");
            object.insert(
                "correct_prompt".into(),
                json!(include_str!("../processor/prompts/correct.txt")),
            );
            object.insert(
                "themes_prompt".into(),
                json!(include_str!("../processor/prompts/themes.txt")),
            );
            object.insert(
                "title_prompt".into(),
                json!(include_str!("../processor/prompts/title.txt")),
            );
        }
        let count = types.len();
        value["schema_version"] = json!(2);
        let migrated: Config = serde_json::from_value(value)?;
        validate(&migrated)?;
        tx.execute(
            "UPDATE meta SET value=?1 WHERE key='processing_config'",
            [serde_json::to_string(&migrated)?],
        )?;
        tx.commit()?;
        eprintln!(
            "{}",
            json!({"timestamp":now(),"event":"processing_config_migrated","from_version":1,"to_version":2,"diary_type_count":count,"backup_key":"processing_config_v1_backup"})
        );
    }
    Ok(())
}
pub fn config(db: &Connection) -> Result<Config> {
    Ok(serde_json::from_str(
        &store::meta(db, "processing_config")?
            .ok_or_else(|| Error::bad("Missing processing settings"))?,
    )?)
}
pub fn envelope(config: &Config) -> Result<Value> {
    let value = serde_json::to_value(config)?;
    Ok(json!({"etag":hash(&serde_json::to_vec(&value)?),"config":value}))
}
#[test]
fn diary_templates_must_include_the_transcript_placeholder() {
    let original = defaults();
    validate(&original).unwrap();
    for field in ["correct", "themes", "title"] {
        let mut changed = original.clone();
        let kind = &mut changed.diary_types[0];
        let prompt = match field {
            "correct" => &mut kind.correct_prompt,
            "themes" => &mut kind.themes_prompt,
            _ => &mut kind.title_prompt,
        };
        *prompt = "Instructions without transcript".into();
        assert!(validate(&changed).is_err());
    }
}
pub fn validate(config: &Config) -> Result<()> {
    let prompt = |s: &str| !s.trim().is_empty() && s.len() <= 32768 && !s.contains('\0');
    if config.schema_version != 2
        || !prompt(&config.task_prompt)
        || config.diary_types.is_empty()
        || config.diary_types.len() > 64
    {
        return Err(Error::bad("Invalid processing settings"));
    }
    let mut ids = std::collections::HashSet::new();
    for t in &config.diary_types {
        if t.id.is_empty()
            || t.id.len() > 48
            || !t.id.as_bytes()[0].is_ascii_lowercase()
            || !t
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
            || !ids.insert(&t.id)
            || t.name.trim().is_empty()
            || t.name.chars().count() > 100
            || t.name.chars().any(|c| c.is_control())
            || !prompt(&t.correct_prompt)
            || !prompt(&t.themes_prompt)
            || !prompt(&t.title_prompt)
            || [&t.correct_prompt, &t.themes_prompt, &t.title_prompt]
                .iter()
                .any(|value| !value.contains("{text}"))
        {
            return Err(Error::bad("Invalid diary type"));
        }
    }
    Ok(())
}
pub fn set_config(
    state: &State,
    device: &str,
    request: Uuid,
    expected: &str,
    new: Config,
) -> Result<Value> {
    validate(&new)?;
    let payload = json!({"expected_etag":expected,"config":new});
    let response = {
        let mut db = state.lock()?;
        let tx = db.transaction()?;
        if let Some(old) = store::receipt(&tx, device, "processing_config", &request, &payload)? {
            drop(tx);
            drop(db);
            mirror_config(state)?;
            return Ok(old);
        }
        let old = envelope(&config(&tx)?)?;
        if old["etag"] != expected {
            let mut e = Error::conflict("CONFIG_CONFLICT", "Processing settings changed");
            e.current = Some(old);
            return Err(e);
        }
        let used: Vec<String> = tx
            .prepare(
                "SELECT DISTINCT COALESCE(diary_type,'diary') FROM recordings WHERE kind='diary'",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        if used
            .iter()
            .any(|id| !new.diary_types.iter().any(|t| &t.id == id))
        {
            return Err(Error::bad(
                "Used diary types must be retained; disable them instead",
            ));
        }
        tx.execute(
            "UPDATE meta SET value=?1 WHERE key='processing_config'",
            [serde_json::to_string(&new)?],
        )?;
        let response = envelope(&new)?;
        store::save_receipt(
            &tx,
            device,
            "processing_config",
            &request,
            &payload,
            &response,
        )?;
        tx.commit()?;
        response
    };
    mirror_config(state)?;
    Ok(response)
}
pub fn mirror_config(state: &State) -> Result<()> {
    let c = config(&*state.lock()?)?;
    let root = state.root.join("processing");
    mkdir(&root)?;
    store::atomic_file(&root.join("config.json"), &serde_json::to_vec_pretty(&c)?)?;
    store::atomic_file(&root.join("task.txt"), c.task_prompt.as_bytes())?;
    let diary = root.join("diary");
    mkdir(&diary)?;
    for t in c.diary_types {
        let dir = diary.join(t.id);
        mkdir(&dir)?;
        store::atomic_file(&dir.join("correct.txt"), t.correct_prompt.as_bytes())?;
        store::atomic_file(&dir.join("themes.txt"), t.themes_prompt.as_bytes())?;
        store::atomic_file(&dir.join("title.txt"), t.title_prompt.as_bytes())?;
    }
    Ok(())
}
pub fn safe_path(root: &Path, path: &str) -> Result<std::path::PathBuf> {
    if path.is_empty()
        || path.len() > 1024
        || path.contains(['\\', '\0'])
        || path.chars().any(|c| c.is_control())
    {
        return Err(Error::bad("Invalid diary path"));
    }
    let p = Path::new(path);
    if p.is_absolute()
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
    let mut target = root.to_path_buf();
    for c in p.components() {
        target.push(c);
        if let Ok(m) = fs::symlink_metadata(&target) {
            if m.file_type().is_symlink() {
                return Err(Error::bad("Symlink forbidden"));
            }
        }
    }
    Ok(target)
}
pub fn asset(db: &Connection, id: &str) -> Result<Option<Value>> {
    Ok(db.query_row("SELECT path,revision,sha256,size,kind,recording_id,deleted,updated_at FROM diary_assets WHERE id=?1",[id],|r|Ok(json!({"id":id,"path":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(1)? as u64,"sha256":r.get::<_,String>(2)?,"size":r.get::<_,i64>(3)? as u64,"kind":r.get::<_,String>(4)?,"recording_id":r.get::<_,Option<String>>(5)?,"deleted":r.get::<_,bool>(6)?,"updated_at":r.get::<_,String>(7)?}))).optional()?)
}
pub fn list(db: &Connection) -> Result<Value> {
    let ids: Vec<String> = db
        .prepare("SELECT id FROM diary_assets ORDER BY path")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(
        json!({"files":ids.into_iter().map(|id|asset(db,&id).map(|v|v.unwrap())).collect::<Result<Vec<_>>>()?}),
    )
}
fn materialize(state: &State, meta: &Value) -> Result<()> {
    let root = state.root.join("diary");
    let target = safe_path(
        &root,
        meta["path"]
            .as_str()
            .ok_or_else(|| Error::bad("Invalid path"))?,
    )?;
    if meta["deleted"] == true {
        if target.exists() {
            fs::remove_file(target)?;
        }
        return Ok(());
    }
    let rel = target.strip_prefix(&root).unwrap();
    let mut parent = root;
    for c in rel.parent().unwrap().components() {
        parent.push(c);
        mkdir(&parent)?;
    }
    let data = store::safe_read(
        &state
            .root
            .join("asset_blobs")
            .join(meta["sha256"].as_str().unwrap()),
        AUDIO_LIMIT,
    )?;
    if hash(&data) != meta["sha256"] || data.len() as u64 != meta["size"].as_u64().unwrap() {
        return Err(Error::bad("Asset integrity failure"));
    }
    store::atomic_file(&target, &data)
}
pub fn reconcile(state: &State) -> Result<()> {
    let db = state.lock()?;
    let removals: Vec<String> = db
        .prepare("SELECT path FROM diary_asset_removals")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for path in removals {
        let reused: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM diary_assets WHERE path=?1 AND deleted=0)",
            [&path],
            |r| r.get(0),
        )?;
        if !reused {
            let target = safe_path(&state.root.join("diary"), &path)?;
            if target.exists() {
                fs::remove_file(&target)?;
                fs::File::open(target.parent().unwrap())?.sync_all()?;
            }
        }
        db.execute("DELETE FROM diary_asset_removals WHERE path=?1", [&path])?;
    }
    let ids: Vec<String> = db
        .prepare("SELECT id FROM diary_asset_projection")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for id in ids {
        if let Some(meta) = asset(&db, &id)? {
            materialize(state, &meta)?;
        }
        db.execute("DELETE FROM diary_asset_projection WHERE id=?1", [&id])?;
    }
    Ok(())
}
/// Caller streams into an immutable blob before committing metadata. Orphan blobs
/// after rollback are harmless and preserve the previous authoritative version.
pub fn put_asset(
    tx: &Connection,
    id: &str,
    path: &str,
    sha: &str,
    size: u64,
    kind: &str,
    recording: Option<&str>,
    deleted: bool,
) -> Result<Value> {
    let old = asset(tx, id)?;
    if let Some(old) = &old {
        if old["path"] != path {
            tx.execute(
                "INSERT OR IGNORE INTO diary_asset_removals VALUES(?1)",
                [old["path"].as_str().unwrap()],
            )?;
        }
    }
    let revision = old
        .map(|v| v["revision"].as_u64().unwrap())
        .unwrap_or(0)
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or_else(|| Error::bad("Asset revision exhausted"))?;
    let updated = now();
    tx.execute("INSERT INTO diary_assets VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(id) DO UPDATE SET path=excluded.path,revision=excluded.revision,sha256=excluded.sha256,size=excluded.size,kind=excluded.kind,recording_id=excluded.recording_id,deleted=excluded.deleted,updated_at=excluded.updated_at",params![id,path,revision as i64,sha,size as i64,kind,recording,deleted,updated])?;
    tx.execute(
        "INSERT OR IGNORE INTO diary_asset_projection VALUES(?1)",
        [id],
    )?;
    let meta = asset(tx, id)?.unwrap();
    tx.execute(
        "INSERT INTO diary_asset_versions VALUES(?1,?2,?3)",
        params![id, revision as i64, meta.to_string()],
    )?;
    Ok(meta)
}
pub fn store_blob(state: &State, data: &[u8]) -> Result<String> {
    let sha = hash(data);
    let path = state.root.join("asset_blobs").join(&sha);
    if path.exists() {
        if store::safe_read(&path, AUDIO_LIMIT)? != data {
            return Err(Error::bad("Asset integrity failure"));
        }
    } else {
        store::atomic_file(&path, data)?;
    }
    Ok(sha)
}
pub fn source_in_tx(
    state: &State,
    tx: &Connection,
    id: &str,
    folder: &str,
    extension: &str,
    data: &[u8],
) -> Result<()> {
    let path = format!("{folder}/{id}.{extension}");
    let sha = store_blob(state, data)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM diary_assets WHERE path=?1)",
        [&path],
        |r| r.get(0),
    )?;
    if !exists {
        put_asset(
            tx,
            &Uuid::new_v4().to_string(),
            &path,
            &sha,
            data.len() as u64,
            if folder == "Recordings" {
                "audio"
            } else {
                "text"
            },
            Some(id),
            false,
        )?;
    }
    Ok(())
}
pub fn source(state: &State, id: &str, folder: &str, extension: &str, data: &[u8]) -> Result<()> {
    {
        let mut db = state.lock()?;
        let tx = db.transaction()?;
        source_in_tx(state, &tx, id, folder, extension, data)?;
        tx.commit()?;
    }
    reconcile(state)
}
/// Bridge historical text records and the new asset manifest in the same
/// transaction. Public paths use the friendly legacy name, not storage UUIDs.
pub fn legacy_to_asset(state: &State, tx: &Connection, id: &str) -> Result<()> {
    let Some(value) = store::diary_file(tx, id)? else {
        return Ok(());
    };
    let file = &value["file"];
    let friendly = file["name"]
        .as_str()
        .ok_or_else(|| Error::bad("Missing legacy name"))?;
    let mut path = friendly.to_owned();
    let occupied: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM diary_assets WHERE path=?1 AND id!=?2)",
        params![path, id],
        |r| r.get(0),
    )?;
    if file["deleted"] == true && occupied {
        path = format!("LegacyDeleted/{id}/{friendly}");
    }
    if file["deleted"] == true {
        if let Some(old) = asset(tx, id)? {
            if old["path"]
                .as_str()
                .is_some_and(|p| p.starts_with(&format!("LegacyDeleted/{id}/")))
            {
                path = old["path"].as_str().unwrap().to_owned();
            }
        }
    }
    safe_path(&state.root.join("diary"), &path)?;
    let revision = file["revision"].as_u64().unwrap();
    let old = asset(tx, id)?;
    if old.as_ref().is_some_and(|v| {
        v["revision"] == revision
            && v["path"] == path
            && v["deleted"] == file["deleted"]
            && (file["deleted"] == true || v["sha256"] == file["sha256"])
    }) {
        return Ok(());
    }
    let text: String = tx.query_row("SELECT text FROM diary_files WHERE id=?1", [id], |r| {
        r.get(0)
    })?;
    let sha = store_blob(state, text.as_bytes())?;
    let occupied: Option<String> = tx
        .query_row(
            "SELECT id FROM diary_assets WHERE path=?1 AND id!=?2",
            params![path, id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(occupied) = occupied {
        let mut e = Error::conflict("PATH_CONFLICT", "Legacy filename belongs to another asset");
        e.current = asset(tx, &occupied)?;
        return Err(e);
    }
    let meta = put_asset(
        tx,
        id,
        &path,
        &sha,
        text.len() as u64,
        &format!("legacy_{}", file["kind"].as_str().unwrap()),
        file["recording_id"].as_str(),
        file["deleted"] == true,
    )?;
    if meta["revision"] != revision {
        tx.execute(
            "DELETE FROM diary_asset_versions WHERE id=?1 AND revision=?2",
            params![id, meta["revision"].as_u64().unwrap() as i64],
        )?;
        tx.execute(
            "UPDATE diary_assets SET revision=?1 WHERE id=?2",
            params![revision as i64, id],
        )?;
        let meta = asset(tx, id)?.unwrap();
        tx.execute(
            "INSERT OR REPLACE INTO diary_asset_versions VALUES(?1,?2,?3)",
            params![id, revision as i64, meta.to_string()],
        )?;
    }
    Ok(())
}
pub fn ensure_legacy(state: &State, tx: &Connection) -> Result<()> {
    let ids: Vec<String> = tx
        .prepare("SELECT id FROM diary_files ORDER BY deleted,id")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    for id in ids {
        legacy_to_asset(state, tx, &id)?;
    }
    Ok(())
}
pub fn asset_to_legacy(state: &State, tx: &Connection, meta: &Value) -> Result<()> {
    let id = meta["id"].as_str().unwrap();
    if store::diary_file(tx, id)?.is_none() {
        return Ok(());
    }
    let path = meta["path"].as_str().unwrap();
    let deleted = meta["deleted"] == true;
    let legacy_name: String =
        tx.query_row("SELECT name FROM diary_files WHERE id=?1", [id], |r| {
            r.get(0)
        })?;
    let path = if deleted && Path::new(path).components().count() != 1 {
        legacy_name.as_str()
    } else {
        path
    };
    if Path::new(path).components().count() != 1
        || !path.ends_with(".md")
        || path.len() > 180
        || path.starts_with('.')
    {
        return Err(Error::bad(
            "Legacy Markdown requires a flat Markdown filename",
        ));
    }
    let text = String::from_utf8(store::safe_read(
        &state
            .root
            .join("asset_blobs")
            .join(meta["sha256"].as_str().unwrap()),
        TEXT_LIMIT,
    )?)
    .map_err(|_| Error::bad("Legacy Markdown must be UTF-8"))?;
    // Legacy clients require embedded identity; retain that pre-existing rule.
    if meta["deleted"] != true && !store::file_identity(&text, id) {
        return Err(Error::bad("Legacy Markdown must retain its file identity"));
    }
    let revision = meta["revision"].as_u64().unwrap() as i64;
    tx.execute("UPDATE diary_files SET name=?1,revision=?2,text=CASE WHEN ?3 THEN text ELSE ?4 END,deleted=?3,updated_at=?5 WHERE id=?6",params![path,revision,meta["deleted"]==true,text,now(),id])?;
    let stored: String = tx.query_row("SELECT text FROM diary_files WHERE id=?1", [id], |r| {
        r.get(0)
    })?;
    tx.execute(
        "INSERT INTO diary_versions VALUES(?1,?2,?3,?4,?5)",
        params![id, revision, stored, path, meta["deleted"] == true],
    )?;
    Ok(())
}
/// Persist natural theme labels separately from encoded filenames. User-created
/// Links files participate too; their basename is the initial natural label.
pub fn theme_assets(db: &Connection) -> Result<Vec<(String, String, String)>> {
    let rows:Vec<(String,String,Option<String>)>=db.prepare("SELECT a.id,a.path,l.label FROM diary_assets a LEFT JOIN diary_theme_labels l ON l.id=a.id WHERE a.deleted=0 AND a.path LIKE 'Links/%.md' ORDER BY a.path")?.query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?.collect::<std::result::Result<_,_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, path, label)| {
            let stem = path.strip_prefix("Links/")?.strip_suffix(".md")?;
            let label = label.unwrap_or_else(|| stem.to_owned());
            if label.trim().is_empty()
                || label.chars().count() > 120
                || label.chars().any(|c| c.is_control())
            {
                None
            } else {
                Some((id, path, label))
            }
        })
        .collect())
}
pub fn known_themes(db: &Connection) -> Result<Vec<String>> {
    Ok(theme_assets(db)?
        .into_iter()
        .map(|(_, _, label)| label)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .take(100)
        .collect())
}
/// Remove only whole wiki-link lines targeting the replaced page; preserve
/// other page text and links. Archived Markdown itself stays byte-identical.
fn remove_backlinks(state: &State, tx: &Connection, old_path: &str) -> Result<()> {
    let target = Path::new(old_path)
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or("");
    for (id, path, _) in theme_assets(tx)? {
        let meta = asset(tx, &id)?.unwrap();
        let bytes = store::safe_read(
            &state
                .root
                .join("asset_blobs")
                .join(meta["sha256"].as_str().unwrap()),
            AUDIO_LIMIT,
        )?;
        let text = String::from_utf8(bytes).map_err(|_| Error::bad("Theme file is not UTF-8"))?;
        let updated = text
            .split_inclusive('\n')
            .filter(|line| {
                let line = line.trim_end_matches(['\r', '\n']);
                !line
                    .strip_prefix("[[")
                    .and_then(|v| v.strip_suffix("]]"))
                    .is_some_and(|link| link.split('|').next() == Some(target))
            })
            .collect::<String>();
        if updated != text {
            let sha = store_blob(state, updated.as_bytes())?;
            put_asset(
                tx,
                &id,
                &path,
                &sha,
                updated.len() as u64,
                "link",
                None,
                false,
            )?;
        }
    }
    Ok(())
}
pub fn publish(state: &State, id: &str, result: &Value) -> Result<()> {
    let mut db = state.lock()?;
    let tx = db.transaction()?;
    let reprocessing: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM diary_reprocess WHERE recording_id=?1)",
        [id],
        |r| r.get(0),
    )?;
    let previous_id: Option<String> = tx.query_row(
        "SELECT id FROM diary_assets WHERE recording_id=?1 AND kind IN ('note','legacy_processed') AND deleted=0 ORDER BY CASE kind WHEN 'note' THEN 0 ELSE 1 END LIMIT 1", [id], |r| r.get(0)).optional()?;
    if previous_id.is_some() && !reprocessing {
        tx.execute(
            "UPDATE recordings SET state='ready',stage='done' WHERE id=?1",
            [id],
        )?;
        tx.commit()?;
        drop(db);
        return reconcile(state);
    }
    let previous = previous_id
        .as_deref()
        .map(|old_id| asset(&tx, old_id))
        .transpose()?
        .flatten();
    let (type_id, date, created): (String, Option<String>, String) = tx.query_row(
        "SELECT COALESCE(diary_type,'diary'),diary_date,created_at FROM recordings WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let c = config(&tx)?;
    let t = c
        .diary_types
        .iter()
        .find(|t| t.id == type_id)
        .ok_or_else(|| Error::bad("Missing diary type"))?;
    let date = date.unwrap_or_else(|| created[..10].into());
    let parsed = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d")
        .map_err(|_| Error::bad("Invalid diary date"))?;
    // Percent encoding preserves distinct labels (C#, C++, paths), while a
    // bounded stem and digest keep Unicode filenames below filesystem limits.
    let clean = |s: &str| {
        let mut out = String::new();
        for c in s.trim().chars() {
            if c.is_control() || "/\\:*?\"<>|[]#%^".contains(c) {
                let mut bytes = [0u8; 4];
                for b in c.encode_utf8(&mut bytes).as_bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            } else {
                out.push(c);
            }
        }
        if out == "." || out == ".." || out.is_empty() {
            out = format!("Запись-{}", &hash(s.as_bytes())[..12]);
        }
        if out.starts_with(".pts-") || out.starts_with(".ltt-") {
            out.insert(0, '_');
        }
        if out.len() > 160 {
            let mut end = 140;
            while !out.is_char_boundary(end) {
                end -= 1;
            }
            out = format!("{}-{}", &out[..end], &hash(s.as_bytes())[..12]);
        }
        out
    };
    let title = clean(result["title"].as_str().unwrap());
    let display_name = if t.append_date {
        format!(
            "{} {}",
            result["title"].as_str().unwrap(),
            parsed.format("%d.%m.%Y")
        )
    } else {
        result["title"].as_str().unwrap().to_owned()
    };
    let mut name = if t.append_date {
        format!("{} {}", title, parsed.format("%d.%m.%Y"))
    } else {
        title
    };
    let collision: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM diary_assets WHERE path=?1 AND id!=?2)",
        params![
            format!("Notes/{name}.md"),
            previous_id.as_deref().unwrap_or("")
        ],
        |r| r.get(0),
    )?;
    if collision {
        name = format!("{name} {id}");
    }
    let existing_themes = theme_assets(&tx)?;
    let themes: Vec<(String, String)> = result["themes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            let label = v.as_str().unwrap();
            let file = existing_themes
                .iter()
                .find(|(_, _, l)| l == label)
                .map(|(_, p, _)| {
                    p.strip_prefix("Links/")
                        .unwrap()
                        .strip_suffix(".md")
                        .unwrap()
                        .to_owned()
                })
                .unwrap_or_else(|| clean(label));
            (file, label.to_owned())
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let links = themes
        .iter()
        .map(|(file, label)| {
            if file == label {
                format!("[[{file}]]")
            } else {
                format!("[[{file}|{}]]", label.replace(['[', ']', '|'], " "))
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = format!(
        "# {display_name}\n\n#### Type: #{}\n\n{}\n\n\n#### Links:\n{}\n\nAudio File name: {id}.mp3\nText File name: {id}.txt\nDate: {}\n",
        t.id,
        result["text"].as_str().unwrap(),
        links,
        parsed.format("%d.%m.%Y")
    );
    // Archive the latest committed file bytes, not the old model output. A
    // synchronized edit/rename arriving during generation is included as well.
    if let Some(old) = &previous {
        let old_path = old["path"].as_str().unwrap();
        let old_id = old["id"].as_str().unwrap();
        let old_sha = old["sha256"].as_str().unwrap();
        let old_bytes =
            store::safe_read(&state.root.join("asset_blobs").join(old_sha), AUDIO_LIMIT)?;
        if hash(&old_bytes) != old_sha || old_bytes.len() as u64 != old["size"].as_u64().unwrap() {
            return Err(Error::bad("Previous note integrity failure"));
        }
        let filename = Path::new(old_path)
            .file_stem()
            .and_then(|v| v.to_str())
            .unwrap_or("note");
        let mut end = filename.len().min(120);
        while !filename.is_char_boundary(end) {
            end -= 1;
        }
        let archive = format!(
            "Old_pages/{}-{}-{}.md",
            chrono::Utc::now().format("%Y%m%dT%H%M%S%.9fZ"),
            old_id,
            &filename[..end]
        );
        safe_path(&state.root.join("diary"), &archive)?;
        put_asset(
            &tx,
            &Uuid::new_v4().to_string(),
            &archive,
            old_sha,
            old_bytes.len() as u64,
            "archive",
            Some(id),
            false,
        )?;
        let prior_paths: Vec<String> = tx
            .prepare("SELECT metadata FROM diary_asset_versions WHERE id=?1")?
            .query_map([old_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter_map(|v| v["path"].as_str().map(str::to_owned))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for path in prior_paths {
            remove_backlinks(state, &tx, &path)?;
        }
        // Historical flat-page clients cannot represent nested Notes/ paths;
        // retain their old identity as a tombstone while the new page is modern.
        if old["kind"] == "legacy_processed" {
            let dead = put_asset(
                &tx,
                old_id,
                old_path,
                old_sha,
                old_bytes.len() as u64,
                "legacy_processed",
                Some(id),
                true,
            )?;
            asset_to_legacy(state, &tx, &dead)?;
        }
    }
    let sha = store_blob(state, text.as_bytes())?;
    let note_id = previous
        .as_ref()
        .filter(|v| v["kind"] == "note")
        .and_then(|v| v["id"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    put_asset(
        &tx,
        &note_id,
        &format!("Notes/{name}.md"),
        &sha,
        text.len() as u64,
        "note",
        Some(id),
        false,
    )?;
    for (theme, label) in themes {
        let path = format!("Links/{theme}.md");
        let existing: Option<String> = tx
            .query_row("SELECT id FROM diary_assets WHERE path=?1", [&path], |r| {
                r.get(0)
            })
            .optional()?;
        let asset_id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());
        let old = asset(&tx, &asset_id)?;
        let mut text = if let Some(meta) = old {
            if meta["deleted"] == true {
                "#link\n".to_owned()
            } else {
                String::from_utf8(store::safe_read(
                    &state
                        .root
                        .join("asset_blobs")
                        .join(meta["sha256"].as_str().unwrap()),
                    AUDIO_LIMIT,
                )?)
                .map_err(|_| Error::bad("Theme file is not UTF-8"))?
            }
        } else {
            "#link\n".to_owned()
        };
        tx.execute("INSERT INTO diary_theme_labels VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET label=excluded.label",params![asset_id,label])?;
        let link = if name == display_name {
            format!("[[{name}]]")
        } else {
            format!("[[{name}|{}]]", display_name.replace(['[', ']', '|'], " "))
        };
        if !text.lines().any(|l| l == link) {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("{link}\n"));
        }
        let sha = store_blob(state, text.as_bytes())?;
        put_asset(
            &tx,
            &asset_id,
            &path,
            &sha,
            text.len() as u64,
            "link",
            None,
            false,
        )?;
    }
    tx.execute("UPDATE recordings SET result_text=?1,result_title=?2,result_description=?1,result_model=?3,result_prompt_version=?4,state='ready',stage='done',attempts=0,next_attempt=0,error=NULL WHERE id=?5",params![result["text"].as_str(),result["title"].as_str(),result["model"].as_str(),result["prompt_version"].as_str(),id])?;
    tx.execute("DELETE FROM diary_reprocess WHERE recording_id=?1", [id])?;
    tx.execute(
        "UPDATE processing_batch SET closed=1 WHERE recording_id=?1 AND stage='llm'",
        [id],
    )?;
    tx.commit()?;
    drop(db);
    if reprocessing {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "{}",
            json!({
                "timestamp": now(),
                "event": "diary_reprocess_published",
                "recording_id": id,
                "archive_count": usize::from(previous.is_some()),
                "metadata_committed": true
            })
        );
    }
    reconcile(state)
}
