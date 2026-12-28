use crate::*;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::Arc,
};
use uuid::Uuid;
mod instruction_modules;
mod recurrence;
mod task_move;
pub use task_move::MoveRequest;

const DEPENDENT_RECORDS: &str = "dependent_records";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub kind: String,
    pub id: String,
    pub revision: u64,
    pub value: Value,
    pub deleted: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub kind: String,
    pub id: String,
    pub base_revision: u64,
    pub value: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncRequest {
    pub request_id: Uuid,
    pub database_id: Uuid,
    pub personal_project_id: Uuid,
    pub changes: Vec<Change>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recurrence_bases: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_move_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_v1: Option<MoveRequest>,
    #[serde(
        default,
        deserialize_with = "instruction_modules::deserialize_floor",
        skip_serializing_if = "Option::is_none"
    )]
    pub requires_instruction_modules: Option<bool>,
}

#[derive(Default)]
pub struct ClientCapabilities {
    pub recurrence: bool,
    pub task_move: bool,
    pub instruction_modules: bool,
}

pub fn open(root: PathBuf, models: Option<Models>) -> Result<Shared> {
    fs::create_dir_all(&root)?;
    if fs::symlink_metadata(&root)?.file_type().is_symlink() {
        return Err(Error::bad("Data root must not be a symlink"));
    }
    for sub in ["audio", "uploads", "diary"] {
        let p = root.join(sub);
        fs::create_dir_all(&p)?;
        if fs::symlink_metadata(p)?.file_type().is_symlink() {
            return Err(Error::bad("Unsafe data directory"));
        }
    }
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    let dbpath = root.join("sync.sqlite3");
    if dbpath.exists() && fs::symlink_metadata(&dbpath)?.file_type().is_symlink() {
        return Err(Error::bad("Unsafe database path"));
    }
    let conn = Connection::open(&dbpath)?;
    fs::set_permissions(&dbpath, fs::Permissions::from_mode(0o600))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
      CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY,name TEXT NOT NULL,role TEXT NOT NULL,key_hash TEXT UNIQUE NOT NULL,revoked INTEGER NOT NULL DEFAULT 0,created_at TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS records(kind TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,value TEXT NOT NULL,deleted INTEGER NOT NULL,PRIMARY KEY(kind,id));
      CREATE TABLE IF NOT EXISTS receipts(device_id TEXT NOT NULL,route TEXT NOT NULL,request_id TEXT NOT NULL,payload_hash TEXT NOT NULL,response TEXT NOT NULL,PRIMARY KEY(device_id,route,request_id));
      CREATE TABLE IF NOT EXISTS recordings(id TEXT PRIMARY KEY,kind TEXT NOT NULL,project_id TEXT,created_at TEXT NOT NULL,audio_sha256 TEXT NOT NULL,audio_bytes INTEGER NOT NULL,state TEXT NOT NULL,stage TEXT NOT NULL,transcript TEXT,result_text TEXT,task_id TEXT,attempts INTEGER NOT NULL DEFAULT 0,next_attempt INTEGER NOT NULL DEFAULT 0,error TEXT);
      CREATE TABLE IF NOT EXISTS diary_files(id TEXT PRIMARY KEY,recording_id TEXT NOT NULL,kind TEXT NOT NULL,name TEXT NOT NULL,revision INTEGER NOT NULL,text TEXT NOT NULL,deleted INTEGER NOT NULL,updated_at TEXT NOT NULL,UNIQUE(recording_id,kind));
      CREATE TABLE IF NOT EXISTS diary_versions(file_id TEXT NOT NULL,revision INTEGER NOT NULL,text TEXT NOT NULL,name TEXT NOT NULL,deleted INTEGER NOT NULL,PRIMARY KEY(file_id,revision));")?;
    // Additive migration: preserve every existing recording and legacy result.
    let migration = conn.unchecked_transaction()?;
    for column in [
        "result_title",
        "result_description",
        "result_model",
        "result_prompt_version",
        "blocked_protocol",
        "diary_type",
        "diary_date",
        "task_project_id",
    ] {
        let exists: bool = migration
            .prepare("PRAGMA table_info(recordings)")?
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .iter()
            .any(|name| name == column);
        if !exists {
            migration.execute(
                &format!("ALTER TABLE recordings ADD COLUMN {column} TEXT"),
                [],
            )?;
        }
    }
    let has_category = migration
        .prepare("PRAGMA table_info(recordings)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .iter()
        .any(|name| name == "category");
    if !has_category {
        migration.execute(
            "ALTER TABLE recordings ADD COLUMN category TEXT NOT NULL DEFAULT 'active'",
            [],
        )?;
    }
    migration.execute_batch("CREATE TABLE IF NOT EXISTS processing_round (id INTEGER PRIMARY KEY CHECK(id=1), round_id TEXT NOT NULL, phase TEXT NOT NULL); CREATE TABLE IF NOT EXISTS processing_batch (recording_id TEXT NOT NULL,stage TEXT NOT NULL,closed INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(recording_id,stage));")?;
    let has_queue_order = migration
        .prepare("PRAGMA table_info(recordings)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .iter()
        .any(|name| name == "queue_order");
    if !has_queue_order {
        migration.execute_batch("ALTER TABLE recordings ADD COLUMN queue_order INTEGER NOT NULL DEFAULT 0; UPDATE recordings SET queue_order=rowid;")?;
    }
    migration.execute_batch("CREATE TABLE IF NOT EXISTS diary_reprocess(recording_id TEXT PRIMARY KEY,request_id TEXT NOT NULL);")?;
    task_move::migrate(&migration)?;
    migration.commit()?;
    conn.execute(
        "INSERT OR IGNORE INTO meta VALUES('server_id',?1)",
        [Uuid::new_v4().to_string()],
    )?;
    conn.execute("INSERT OR IGNORE INTO meta VALUES('revision','0')", [])?;
    let state = Arc::new(State {
        root,
        db: Mutex::new(conn),
        models,
    });
    crate::diary::init(&state)?;
    Ok(state)
}
pub fn meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}
pub fn revision(conn: &Connection) -> Result<u64> {
    Ok(meta(conn, "revision")?
        .unwrap_or("0".into())
        .parse()
        .unwrap_or(0))
}
pub fn bump(conn: &Connection) -> Result<u64> {
    let n = revision(conn)?
        .checked_add(1)
        .filter(|n| *n <= i64::MAX as u64)
        .ok_or_else(|| Error::bad("Revision exhausted"))?;
    conn.execute(
        "UPDATE meta SET value=?1 WHERE key='revision'",
        [n.to_string()],
    )?;
    Ok(n)
}
pub fn info(conn: &Connection) -> Result<Value> {
    Ok(
        json!({"api_version":1,"server_id":meta(conn,"server_id")?,"database_id":meta(conn,"database_id")?,"personal_project_id":meta(conn,"personal_project_id")?,"capabilities":{"recurrence_fence_v1":true,"task_move_v1":true,"instruction_modules_v1":true,"diary_reprocess":true,"diary_transcript_import":true,"diary_transcript_import_metadata":true,"diary_types":true,"diary_assets":true,"server_backup":true,"processing_config":true,"recording_task_categories":["active","inactive","idea"]}}),
    )
}
pub fn record(conn: &Connection, kind: &str, id: &str) -> Result<Option<Record>> {
    let tuple = conn
        .query_row(
            "SELECT revision,value,deleted FROM records WHERE kind=?1 AND id=?2",
            params![kind, id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    tuple
        .map(|(revision, text, deleted)| {
            Ok(Record {
                kind: kind.into(),
                id: id.into(),
                revision,
                value: serde_json::from_str(&text)?,
                deleted,
            })
        })
        .transpose()
}
pub fn records(conn: &Connection) -> Result<Vec<Record>> {
    let mut stmt =
        conn.prepare("SELECT kind,id,revision,value,deleted FROM records ORDER BY kind,id")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)? as u64,
            r.get::<_, String>(3)?,
            r.get::<_, bool>(4)?,
        ))
    })?;
    let mut result = Vec::new();
    for row in rows {
        let (kind, id, revision, text, deleted) = row?;
        result.push(Record {
            kind,
            id,
            revision,
            value: serde_json::from_str(&text)?,
            deleted,
        });
    }
    Ok(result)
}
pub fn snapshot(conn: &Connection) -> Result<Value> {
    snapshot_since(conn, None)
}
pub fn client_snapshot(
    conn: &mut Connection,
    client: ClientCapabilities,
    after: Option<u64>,
) -> Result<Value> {
    let tx = conn.transaction()?;
    task_move::check_capability(client.task_move, task_move::sequence(&tx)?)?;
    instruction_modules::check_capability(
        client.instruction_modules,
        instruction_modules::required(&tx)?,
    )?;
    snapshot_since(&tx, after)
}
fn snapshot_since(conn: &Connection, after: Option<u64>) -> Result<Value> {
    let mut out = info(conn)?;
    out.as_object_mut().unwrap().remove("api_version");
    out["capabilities"] =
        json!({"recurrence_fence_v1":true,"task_move_v1":true,"instruction_modules_v1":true});
    out["requires_instruction_modules"] = json!(instruction_modules::required(conn)?);
    out["revision"] = json!(revision(conn)?);
    let values = records(conn)?;
    if values.len() > RECORD_LIMIT {
        return Err(Error::bad("Snapshot record limit exceeded"));
    }
    let issues = recurrence::Families::new(&values).issues();
    if !issues.is_empty() {
        out["recurrence_issues"] = json!(issues);
    }
    out["records"] = serde_json::to_value(values)?;
    task_move::snapshot_fields(conn, after, &mut out)?;
    check_response_size(&out)?;
    Ok(out)
}
fn check_response_size(out: &Value) -> Result<()> {
    if serde_json::to_vec(out)?.len() > SNAPSHOT_LIMIT {
        return Err(Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "LIMIT_EXCEEDED",
            "Snapshot exceeds 64 MiB",
        ));
    }
    Ok(())
}
pub fn put(conn: &Connection, kind: &str, id: &str, value: &Value) -> Result<u64> {
    let revision = bump(conn)?;
    conn.execute("INSERT INTO records VALUES(?1,?2,?3,?4,?5) ON CONFLICT(kind,id) DO UPDATE SET revision=excluded.revision,value=excluded.value,deleted=excluded.deleted",params![kind,id,revision as i64,serde_json::to_string(value)?,value.is_null()])?;
    Ok(revision)
}
pub fn receipt(
    conn: &Connection,
    device: &str,
    route: &str,
    id: &Uuid,
    payload: &Value,
) -> Result<Option<Value>> {
    let old=conn.query_row("SELECT payload_hash,response FROM receipts WHERE device_id=?1 AND route=?2 AND request_id=?3",params![device,route,id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    if let Some((digest, response)) = old {
        if digest != hash(&serde_json::to_vec(payload)?) {
            return Err(Error::conflict(
                "IDEMPOTENCY_MISMATCH",
                "Request ID was used with another payload",
            ));
        }
        return Ok(Some(serde_json::from_str(&response)?));
    }
    Ok(None)
}
pub fn save_receipt(
    conn: &Connection,
    device: &str,
    route: &str,
    id: &Uuid,
    payload: &Value,
    response: &Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO receipts VALUES(?1,?2,?3,?4,?5)",
        params![
            device,
            route,
            id.to_string(),
            hash(&serde_json::to_vec(payload)?),
            serde_json::to_string(response)?
        ],
    )?;
    Ok(())
}
fn validate_change(c: &Change) -> Result<()> {
    if !["project", "task", "order", "template"].contains(&c.kind.as_str()) {
        return Err(Error::bad("Unknown record kind"));
    }
    if c.base_revision > i64::MAX as u64 {
        return Err(Error::bad("Invalid base revision"));
    }
    if c.id.len() > 80 {
        return Err(Error::bad("Invalid record ID"));
    }
    if c.kind == "task" {
        let mut parts = c.id.split('/');
        uuid(parts.next().unwrap_or(""))?;
        uuid(parts.next().unwrap_or(""))?;
        if parts.next().is_some() {
            return Err(Error::bad("Invalid task ID"));
        }
    } else if c.kind != "template" || c.id != "global" {
        uuid(&c.id)?;
    }
    if c.value.is_null() {
        return Ok(());
    }
    match c.kind.as_str() {
        "project" => {
            let project: pts_domain::Project = serde_json::from_value(c.value["project"].clone())?;
            project
                .validate()
                .map_err(|_| Error::bad("Invalid project"))?;
            if project.id.to_string() != c.id {
                return Err(Error::bad("Project ID mismatch"));
            }
            if !c.value["parent_project_id"].is_null() {
                uuid(
                    c.value["parent_project_id"]
                        .as_str()
                        .ok_or_else(|| Error::bad("Invalid parent project"))?,
                )?;
            }
        }
        "task" => {
            if serde_json::to_vec(&c.value)?.len() > 262144 {
                return Err(Error::bad("Task exceeds 256 KiB"));
            }
            let mut portable = c.value.clone();
            if let Some(outcome) = portable.as_object_mut().and_then(|v| v.remove("outcome"))
                && (!outcome.is_string() || outcome.as_str().unwrap().len() > 65536)
            {
                return Err(Error::bad("Invalid outcome"));
            }
            let task: pts_domain::Task = serde_json::from_value(portable)?;
            task.validate().map_err(|_| Error::bad("Invalid task"))?;
            if format!("{}/{}", task.project_id, task.id) != c.id {
                return Err(Error::bad("Task ID mismatch"));
            }
        }
        "order" => {
            let ids: Vec<Uuid> = serde_json::from_value(c.value["ids"].clone())?;
            if ids.len() > RECORD_LIMIT || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
                return Err(Error::bad("Invalid task order"));
            }
        }
        "template" => instruction_modules::validate(c)?,
        _ => unreachable!(),
    }
    Ok(())
}
fn validate_changes(changes: &[Change]) -> Result<()> {
    let mut keys = HashSet::new();
    for change in changes {
        validate_change(change)?;
        if !keys.insert((&change.kind, &change.id)) {
            return Err(Error::bad("Duplicate change"));
        }
    }
    Ok(())
}
fn validate_graph(all: &[Record], personal: &str) -> Result<()> {
    let active: HashMap<_, _> = all
        .iter()
        .filter(|v| !v.deleted)
        .map(|r| ((r.kind.as_str(), r.id.as_str()), r))
        .collect();
    if !active.contains_key(&("project", personal)) {
        return Err(Error::bad("Personal project missing"));
    }
    for r in all.iter().filter(|r| !r.deleted) {
        if r.kind == "project" {
            let mut current = Some(r.id.as_str());
            let mut seen = HashSet::new();
            while let Some(id) = current {
                if !seen.insert(id) {
                    return Err(Error::bad("Project hierarchy cycle"));
                }
                let node = active
                    .get(&("project", id))
                    .ok_or_else(|| Error::bad("Parent project missing"))?;
                current = node.value["parent_project_id"].as_str();
            }
        }
        if r.kind == "task" {
            let project = r.value["project_id"].as_str().unwrap_or("");
            if !active.contains_key(&("project", project)) {
                return Err(Error::bad("Task project missing"));
            }
            let mut current = Some(r.value["id"].as_str().unwrap_or(""));
            let mut seen = HashSet::new();
            while let Some(id) = current {
                if !seen.insert(id.to_owned()) {
                    return Err(Error::bad("Task hierarchy cycle"));
                }
                let key = format!("{project}/{id}");
                let node = active
                    .get(&("task", key.as_str()))
                    .ok_or_else(|| Error::bad("Parent task missing"))?;
                current = node.value["parent_task_id"].as_str();
            }
        }
        if r.kind == "order" {
            if !active.contains_key(&("project", r.id.as_str())) {
                return Err(Error::bad("Order project missing"));
            }
            let ids = r.value["ids"]
                .as_array()
                .ok_or_else(|| Error::bad("Invalid task order"))?;
            for id in ids {
                let id = id
                    .as_str()
                    .ok_or_else(|| Error::bad("Invalid task order"))?;
                let key = format!("{}/{id}", r.id);
                if !active.contains_key(&("task", key.as_str())) {
                    return Err(Error::bad("Order task missing"));
                }
            }
        }
        if r.kind == "template"
            && r.id != "global"
            && !active.contains_key(&("project", r.id.as_str()))
        {
            return Err(Error::bad("Template project missing"));
        }
    }
    Ok(())
}
fn refused_change(change: &Change, current: Option<&Record>) -> Value {
    json!({
        "kind":change.kind,"id":change.id,"base_revision":change.base_revision,
        "incoming":change.value,"current":current
    })
}
fn dependency_conflict(change: &Change) -> Value {
    json!({
        "kind":change.kind,"id":change.id,"base_revision":change.base_revision,
        "reason":DEPENDENT_RECORDS
    })
}

pub fn sync(
    conn: &mut Connection,
    device: &str,
    input: SyncRequest,
    accepts_recurrence: bool,
) -> Result<Value> {
    client_sync(
        conn,
        device,
        input,
        ClientCapabilities {
            recurrence: accepts_recurrence,
            ..Default::default()
        },
    )
}
pub fn client_sync(
    conn: &mut Connection,
    device: &str,
    input: SyncRequest,
    client: ClientCapabilities,
) -> Result<Value> {
    if input.changes.len() > RECORD_LIMIT || input.recurrence_bases.len() > RECORD_LIMIT {
        return Err(Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "LIMIT_EXCEEDED",
            "Too many records",
        ));
    }
    let payload = serde_json::to_value(&input)?;
    let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(v) = receipt(&tx, device, "sync", &input.request_id, &payload)? {
        instruction_modules::check_capability(
            client.instruction_modules,
            v["requires_instruction_modules"] == true
                || input.requires_instruction_modules == Some(true),
        )?;
        return Ok(v);
    }
    let move_seq = task_move::sequence(&tx)?;
    task_move::check_capability(client.task_move, move_seq)?;
    task_move::check_capability(client.task_move, u64::from(input.move_v1.is_some()))?;
    let requires_modules = input.requires_instruction_modules == Some(true);
    instruction_modules::check_capability(
        client.instruction_modules,
        requires_modules || instruction_modules::required(&tx)?,
    )?;
    let database_id = input.database_id.to_string();
    let personal_id = input.personal_project_id.to_string();
    let needs_binding = match meta(&tx, "database_id")? {
        Some(id) if id != database_id => {
            return Err(Error::conflict(
                "DATABASE_MISMATCH",
                "Open the matching database or restore into a new file",
            ));
        }
        Some(_) => {
            if meta(&tx, "personal_project_id")?.as_deref() != Some(personal_id.as_str()) {
                return Err(Error::conflict(
                    "DATABASE_MISMATCH",
                    "Personal project identity differs",
                ));
            }
            false
        }
        None => true,
    };
    if input.accepted_move_seq.unwrap_or_default() != move_seq {
        let mut response = snapshot_since(&tx, Some(input.accepted_move_seq.unwrap_or_default()))?;
        response["applied"] = json!([]);
        response["conflicts"] = json!([]);
        response["move_result"] = json!({"status":"stale"});
        check_response_size(&response)?;
        save_receipt(&tx, device, "sync", &input.request_id, &payload, &response)?;
        tx.commit()?;
        return Ok(response);
    }
    let stored = records(&tx)?;
    if needs_binding {
        if !stored.is_empty() || meta(&tx, "personal_project_id")?.is_some() {
            return Err(Error::bad(
                "Unbound database contains records or a personal project",
            ));
        }
    } else {
        validate_graph(&stored, &personal_id)?;
    }
    let retired = task_move::retired(&tx)?;
    if let Some(operation) = &input.move_v1 {
        let response = task_move::apply(
            &mut tx,
            &input,
            operation,
            &stored,
            &retired,
            needs_binding,
            move_seq,
        )?;
        save_receipt(&tx, device, "sync", &input.request_id, &payload, &response)?;
        tx.commit()?;
        return Ok(response);
    }
    validate_changes(&input.changes)?;
    instruction_modules::validate_floor(&input)?;
    if input
        .changes
        .iter()
        .any(|change| task_move::references_retired(change, &retired))
    {
        instruction_modules::activate(&tx, requires_modules)?;
        let mut response = snapshot_since(&tx, Some(move_seq))?;
        response["applied"] = json!([]);
        response["conflicts"] = json!(
            input
                .changes
                .iter()
                .map(|change| {
                    let mut item = dependency_conflict(change);
                    if task_move::references_retired(change, &retired) {
                        item["reason"] = json!("retired_task_address");
                    }
                    item
                })
                .collect::<Vec<_>>()
        );
        check_response_size(&response)?;
        save_receipt(&tx, device, "sync", &input.request_id, &payload, &response)?;
        tx.commit()?;
        return Ok(response);
    }
    let families = recurrence::Families::new(&stored);
    let (mut rejected, mut recurrence_conflicts, mut family_hints) =
        families.rejected(&input.changes, &input.recurrence_bases, false);
    if !recurrence_conflicts.is_empty() && !client.recurrence && input.recurrence_bases.is_empty() {
        return Err(Error::conflict(
            "RECURRENCE_UPGRADE_REQUIRED",
            "Update the desktop client to synchronize recurring tasks",
        ));
    }
    if needs_binding {
        tx.execute(
            "INSERT INTO meta VALUES('database_id',?1),('personal_project_id',?2)",
            params![database_id, personal_id],
        )?;
    }
    let by_key: HashMap<_, _> = stored
        .iter()
        .map(|r| ((r.kind.as_str(), r.id.as_str()), r))
        .collect();
    let mut applied = BTreeMap::new();
    let mut conflicts = Vec::new();
    let mut effective = Vec::new();
    for (index, c) in input.changes.iter().enumerate() {
        if rejected.contains(&index) {
            continue;
        }
        let old = by_key.get(&(c.kind.as_str(), c.id.as_str())).copied();
        let rev = old.map_or(0, |r| r.revision);
        if old.is_some_and(|r| r.value == c.value) {
            applied.insert(index, rev);
        } else if rev != c.base_revision || instruction_modules::is_downgrade(c, old) {
            conflicts.push(refused_change(c, old));
        } else {
            effective.push(index);
        }
    }
    if needs_binding || !effective.is_empty() {
        let mut proposal = tx.savepoint()?;
        let mut writes = BTreeMap::new();
        for &index in &effective {
            let c = &input.changes[index];
            writes.insert(index, put(&proposal, &c.kind, &c.id, &c.value)?);
        }
        match validate_graph(&records(&proposal)?, &personal_id) {
            Ok(()) => {
                proposal.commit()?;
                applied.extend(writes);
            }
            Err(error) if needs_binding => return Err(error),
            Err(_) => {
                proposal.rollback()?;
                proposal.commit()?;
                (rejected, recurrence_conflicts, family_hints) =
                    families.rejected(&input.changes, &input.recurrence_bases, true);
                applied.retain(|index, _| !rejected.contains(index));
                for index in effective {
                    if !rejected.contains(&index) {
                        conflicts.push(dependency_conflict(&input.changes[index]));
                    }
                }
            }
        }
    }
    instruction_modules::activate(&tx, requires_modules)?;
    family_hints.append(&mut conflicts);
    let mut response = snapshot_since(&tx, Some(move_seq))?;
    response["applied"] = json!(
        applied
            .into_iter()
            .map(|(index, revision)| {
                let c = &input.changes[index];
                json!({"kind":c.kind,"id":c.id,"revision":revision})
            })
            .collect::<Vec<_>>()
    );
    response["conflicts"] = json!(family_hints);
    if !recurrence_conflicts.is_empty() {
        response["recurrence_conflicts"] = json!(recurrence_conflicts);
    }
    check_response_size(&response)?;
    save_receipt(&tx, device, "sync", &input.request_id, &payload, &response)?;
    tx.commit()?;
    Ok(response)
}
pub fn projects(conn: &Connection) -> Result<Value> {
    let personal = meta(conn, "personal_project_id")?;
    let values=records(conn)?.into_iter().filter(|r|r.kind=="project"&&!r.deleted&&Some(&r.id)!=personal.as_ref()&&r.value["project"]["archived_at"].is_null()).map(|r|json!({"id":r.id,"name":r.value["project"]["name"],"description":r.value["project"]["description"],"parent_project_id":r.value["parent_project_id"]})).collect::<Vec<_>>();
    Ok(json!({"database_id":meta(conn,"database_id")?,"projects":values}))
}
pub fn project_available(conn: &Connection, id: &str) -> Result<()> {
    if meta(conn, "personal_project_id")? == Some(id.into())
        || record(conn, "project", id)?
            .is_none_or(|r| r.deleted || !r.value["project"]["archived_at"].is_null())
    {
        return Err(Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "PROJECT_UNAVAILABLE",
            "Select an available project",
        ));
    }
    Ok(())
}

pub fn issue_key(conn: &Connection, name: &str, role: &str) -> Result<(String, String)> {
    if !["desktop", "mobile"].contains(&role) || name.trim().is_empty() {
        return Err(Error::bad("Role must be desktop/mobile and name nonempty"));
    }
    let id = Uuid::new_v4().to_string();
    let mut random = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let token = format!(
        "pts_{}",
        random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    conn.execute(
        "INSERT INTO devices(id,name,role,key_hash,created_at) VALUES(?1,?2,?3,?4,?5)",
        params![id, name, role, hash(token.as_bytes()), now()],
    )?;
    Ok((id, token))
}
pub fn authenticate(conn: &Connection, token: &str) -> Result<(String, String)> {
    conn.query_row(
        "SELECT id,role FROM devices WHERE key_hash=?1 AND revoked=0",
        [hash(token.as_bytes())],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| {
        Error::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Valid device key required",
        )
    })
}

pub fn recording(conn: &Connection, id: &str) -> Result<Option<Value>> {
    let row=conn.query_row("SELECT kind,project_id,created_at,audio_sha256,audio_bytes,state,transcript,result_text,task_id,error FROM recordings WHERE id=?1",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)? as u64,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,Option<String>>(7)?,r.get::<_,Option<String>>(8)?,r.get::<_,Option<String>>(9)?))).optional()?;
    let result = row.map(|(kind,project,created,sha,bytes,state,transcript,result_text,task_id,error)|Ok::<Value,Error>(json!({"id":id,"kind":kind,"project_id":project,"created_at":created,"audio_sha256":sha,"audio_bytes":bytes,"state":state,"transcript":transcript,"result_text":result_text,"task_id":if state=="ready"{task_id}else{None},"error":error.map(|s|serde_json::from_str::<Value>(&s)).transpose()?}))).transpose()?;
    if let Some(mut value) = result {
        let fields = conn.query_row("SELECT result_title,result_description,result_model,result_prompt_version FROM recordings WHERE id=?1", [id], |r| Ok([r.get::<_,Option<String>>(0)?,r.get(1)?,r.get(2)?,r.get(3)?]))?;
        for (name, field) in [
            "result_title",
            "result_description",
            "result_model",
            "result_prompt_version",
        ]
        .into_iter()
        .zip(fields)
        {
            value[name] = json!(field);
        }
        let category: String =
            conn.query_row("SELECT category FROM recordings WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        value["category"] = if value["kind"] == "task" {
            json!(category)
        } else {
            Value::Null
        };
        let (diary_type, diary_date): (Option<String>, Option<String>) = conn.query_row(
            "SELECT diary_type,diary_date FROM recordings WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        value["diary_type"] = if value["kind"] == "diary" {
            json!(diary_type.unwrap_or_else(|| "diary".into()))
        } else {
            Value::Null
        };
        value["diary_date"] = json!(diary_date);
        if value["kind"] == "task" && value["state"] == "ready" && !value["task_id"].is_null() {
            let project: Option<String> = conn.query_row(
                "SELECT COALESCE(task_project_id, project_id) FROM recordings WHERE id=?1",
                [id],
                |r| r.get(0),
            )?;
            value["task_project_id"] = json!(project);
        }
        Ok(Some(value))
    } else {
        Ok(None)
    }
}
pub fn atomic_file(path: &Path, data: &[u8]) -> Result<()> {
    if path.exists() && fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(Error::bad("Unsafe file path"));
    }
    let temp = path.with_file_name(format!(".{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        File::open(path.parent().unwrap())?.sync_all()?;
        Ok(())
    })();
    let _ = fs::remove_file(temp);
    result
}
pub fn diary_file(conn: &Connection, id: &str) -> Result<Option<Value>> {
    let row=conn.query_row("SELECT recording_id,kind,name,revision,text,deleted,updated_at FROM diary_files WHERE id=?1",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)? as u64,r.get::<_,String>(4)?,r.get::<_,bool>(5)?,r.get::<_,String>(6)?))).optional()?;
    Ok(row.map(|(recording_id,kind,name,revision,text,deleted,updated_at)|json!({"file":{"id":id,"recording_id":recording_id,"kind":kind,"name":name,"revision":revision,"sha256":hash(text.as_bytes()),"deleted":deleted,"updated_at":updated_at},"text":if deleted{Value::Null}else{json!(text)}})))
}
pub fn diary_list(conn: &Connection) -> Result<Value> {
    let mut stmt = conn.prepare("SELECT id FROM diary_files ORDER BY id")?;
    let mut files = Vec::new();
    for id in stmt.query_map([], |r| r.get::<_, String>(0))? {
        files.push(diary_file(conn, &id?)?.unwrap()["file"].clone());
    }
    Ok(json!({"files":files}))
}
pub fn reconcile_diary(state: &State) -> Result<()> {
    let conn = state.lock()?;
    let mut stmt = conn.prepare("SELECT id,text FROM diary_files WHERE deleted=0")?;
    for item in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, text) = item?;
        crate::diary::mirror_legacy_alias(state, &conn, &id, &text)?;
    }
    Ok(())
}
pub fn publish_diary(
    tx: &Transaction<'_>,
    root: &Path,
    recording_id: &str,
    kind: &str,
    text: &str,
    created: &str,
) -> Result<()> {
    if text.len() > TEXT_LIMIT {
        return Err(Error::bad("Diary text exceeds limit"));
    }
    let id = Uuid::new_v4().to_string();
    let name = format!("{}_{}.{}.md", &created[..10], recording_id, kind);
    let text = format!(
        "---\npts_file_id: {id}\npts_recording_id: {recording_id}\npts_kind: {kind}\n---\n\n{text}"
    );
    atomic_file(
        &root.join("diary").join(format!("{id}.md")),
        text.as_bytes(),
    )?;
    tx.execute(
        "INSERT INTO diary_files VALUES(?1,?2,?3,?4,1,?5,0,?6)",
        params![id, recording_id, kind, name, text, now()],
    )?;
    tx.execute(
        "INSERT INTO diary_versions VALUES(?1,1,?2,?3,0)",
        params![id, text, name],
    )?;
    Ok(())
}

pub fn safe_read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != unsafe { libc::getuid() }
        || meta.len() > limit as u64
    {
        return Err(Error::bad("Unsafe file or file too large"));
    }
    let mut out = Vec::new();
    std::io::Read::by_ref(&mut f)
        .take(limit as u64 + 1)
        .read_to_end(&mut out)?;
    if out.len() > limit {
        return Err(Error::bad("File exceeds limit"));
    }
    Ok(out)
}
pub fn serve_lock(state: &State) -> Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state.root.join("server.lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(Error::bad("Invalid server lock"));
    }
    lock.try_lock().map_err(|_| {
        Error::new(
            StatusCode::CONFLICT,
            "SERVER_RUNNING",
            "Another server is already using this data root",
        )
    })?;
    if crate::backup::clean_stale_snapshots(&state.root).is_err() {
        crate::logging::write(json!({"event":"backup_staging_cleanup_failed","timestamp":now()}));
    }
    state.lock()?.execute("UPDATE recordings SET state=CASE WHEN stage='asr' THEN 'accepted' ELSE 'transcribed' END WHERE state IN ('transcribing','processing')",[])?;
    reconcile_diary(state)?;
    Ok(lock)
}
pub fn file_identity(text: &str, id: &str) -> bool {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return false;
    }
    let mut found = 0;
    for line in lines {
        if line == "---" {
            return found == 1;
        }
        if let Some(value) = line
            .strip_prefix("pts_file_id:")
            .or_else(|| line.strip_prefix("ltt_file_id:"))
        {
            if value.trim() != id {
                return false;
            }
            found += 1;
        }
    }
    false
}

#[cfg(test)]
mod compatibility_tests {
    use super::*;

    #[test]
    fn sync_accepts_legacy_tasks_with_unknown_dates() {
        let project_id = Uuid::new_v4();
        let create = serde_json::from_value(json!({
            "project_id":project_id,"request_id":Uuid::new_v4(),"title":"Historical task"
        }))
        .unwrap();
        let task = pts_domain::Task::from_create(create, Uuid::new_v4()).unwrap();
        let mut value = serde_json::to_value(&task).unwrap();
        assert!(value["created_at"].is_string());
        value["status"] = json!("done");
        let fields = value.as_object_mut().unwrap();
        fields.remove("created_at");
        fields.remove("completed_at");
        let change = Change {
            kind: "task".into(),
            id: format!("{project_id}/{}", task.id),
            base_revision: 0,
            value,
        };
        validate_change(&change).unwrap();
    }

    #[test]
    fn sync_accepts_ideas_and_rejects_ambiguous_categories() {
        let project_id = Uuid::new_v4();
        let create = serde_json::from_value(json!({
            "project_id":project_id,"request_id":Uuid::new_v4(),"title":"Synced idea",
            "extensions":{"pts.idea":true,"custom":"keep"}
        }))
        .unwrap();
        let task = pts_domain::Task::from_create(create, Uuid::new_v4()).unwrap();
        let mut change = Change {
            kind: "task".into(),
            id: format!("{project_id}/{}", task.id),
            base_revision: 0,
            value: serde_json::to_value(task).unwrap(),
        };
        validate_change(&change).unwrap();
        assert_eq!(change.value["extensions"]["custom"], "keep");
        change.value["extensions"]["ltt.inactive"] = json!(true);
        assert!(validate_change(&change).is_err());
        change.value["extensions"]["pts.inactive"] = json!(false);
        validate_change(&change).unwrap();
        change.value["extensions"]["pts.idea"] = json!("true");
        assert!(validate_change(&change).is_err());
    }

    #[test]
    fn legacy_recording_migration_preserves_data_and_is_repeatable() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("sync.sqlite3")).unwrap();
        conn.execute_batch("CREATE TABLE recordings(id TEXT PRIMARY KEY,kind TEXT NOT NULL,project_id TEXT,created_at TEXT NOT NULL,audio_sha256 TEXT NOT NULL,audio_bytes INTEGER NOT NULL,state TEXT NOT NULL,stage TEXT NOT NULL,transcript TEXT,result_text TEXT,task_id TEXT,attempts INTEGER NOT NULL DEFAULT 0,next_attempt INTEGER NOT NULL DEFAULT 0,error TEXT); INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage,transcript,result_text) VALUES('legacy','diary','2026-01-01T00:00:00Z','hash',1,'ready','done','original','processed'); INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage,transcript,result_text) VALUES('legacy-task','task','2026-01-01T00:00:00Z','task-hash',2,'transcribed','llm','task original','task processed');").unwrap();
        drop(conn);
        for _ in 0..2 {
            let state = State::open(dir.path().into(), None).unwrap();
            let value = recording(&state.lock().unwrap(), "legacy")
                .unwrap()
                .unwrap();
            assert_eq!(value["transcript"], "original");
            assert_eq!(value["result_text"], "processed");
            assert!(value["result_title"].is_null());
            assert!(value["category"].is_null());
            let task = recording(&state.lock().unwrap(), "legacy-task")
                .unwrap()
                .unwrap();
            assert_eq!(task["category"], "active");
            assert_eq!(task["transcript"], "task original");
            assert_eq!(task["state"], "transcribed");
        }
    }

    #[test]
    fn diary_identity_accepts_legacy_header_without_changing_id() {
        let id = Uuid::new_v4().to_string();
        assert!(file_identity(
            &format!("---\npts_file_id: {id}\n---\ntext"),
            &id
        ));
        assert!(file_identity(
            &format!("---\nltt_file_id: {id}\n---\ntext"),
            &id
        ));
        assert!(!file_identity(
            &format!("---\npts_file_id: {id}\nltt_file_id: {id}\n---\ntext"),
            &id
        ));
        let dir = tempfile::tempdir().unwrap();
        let state = State::open(dir.path().into(), None).unwrap();
        let (device, key) = issue_key(&state.lock().unwrap(), "device", "desktop").unwrap();
        assert!(key.starts_with("pts_"));
        let legacy = format!("ltt_{}", key.trim_start_matches("pts_"));
        state
            .lock()
            .unwrap()
            .execute(
                "UPDATE devices SET key_hash=?1 WHERE id=?2",
                params![hash(legacy.as_bytes()), device],
            )
            .unwrap();
        assert!(authenticate(&state.lock().unwrap(), &legacy).is_ok());
    }
}
