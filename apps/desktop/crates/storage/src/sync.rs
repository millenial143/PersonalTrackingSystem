//! Owner-only record synchronization. Network I/O is deliberately outside these locks.
use super::agent_instructions::v2 as instructions;
use super::*;
use pts_domain::instruction_modules::{self as instruction_modules, TemplateRecord};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod moves;
mod recurrence;
#[cfg(test)]
use moves::accepted_cursor;
pub use moves::{JournalEntry, cursor_for_fetch};

pub const LIMIT: usize = 64 * 1024 * 1024;
pub const MAX_RECORDS: usize = 50_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub kind: String,
    pub id: String,
    pub revision: u64,
    pub value: Value,
    pub deleted: bool,
}
impl Record {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub server_id: Uuid,
    pub database_id: Option<Uuid>,
    pub personal_project_id: Option<Uuid>,
    pub revision: u64,
    pub records: Vec<Record>,
    #[serde(default)]
    pub conflicts: Vec<Value>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub capabilities: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recurrence_conflicts: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recurrence_issues: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied: Vec<Value>,
    #[serde(default)]
    pub move_seq: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<JournalEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired_task_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub move_result: Value,
    #[serde(default)]
    pub requires_instruction_modules: bool,
}
impl Snapshot {
    pub fn supports_recurrence(&self) -> bool {
        self.capabilities["recurrence_fence_v1"] == true
    }
    pub fn supports_instruction_modules(&self) -> bool {
        self.capabilities["instruction_modules_v1"] == true
    }
    pub fn supports_moves(&self) -> bool {
        self.capabilities["task_move_v1"] == true
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub request: Value,
    pub captured: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    seed_frames: Vec<Uuid>,
    #[serde(default)]
    received_moves: usize,
}

fn bad(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
fn schema(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS sync_baselines(server TEXT NOT NULL,kind TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,value TEXT NOT NULL,PRIMARY KEY(server,kind,id));
      CREATE TABLE IF NOT EXISTS sync_pending(server TEXT PRIMARY KEY,json TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS sync_conflicts(server TEXT NOT NULL,kind TEXT NOT NULL,id TEXT NOT NULL,json TEXT NOT NULL,PRIMARY KEY(server,kind,id));
      CREATE TABLE IF NOT EXISTS sync_conflict_history(id TEXT PRIMARY KEY,json TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS sync_project_parents(project_id TEXT PRIMARY KEY,parent_id TEXT);") .map_err(sql)
}
fn context(root: &Path, expected: &str) -> Result<()> {
    if database::database_info_locked(root)?["context"].as_str() != Some(expected) {
        return Err(bad("Открыта другая база. Обновите настройки синхронизации"));
    }
    Ok(())
}
fn identity(conn: &Connection, key: &str) -> Result<Uuid> {
    let raw: String = conn
        .query_row("SELECT value FROM metadata WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .map_err(sql)?;
    Uuid::parse_str(&raw).map_err(|_| bad("Некорректный ID базы"))
}
pub(super) fn project_parent(conn: &Connection, id: Uuid) -> Result<Option<Uuid>> {
    let personal = identity(conn, "personal_project_id")?;
    if id == personal {
        return Ok(None);
    }
    let mut statement = conn.prepare("SELECT id,path FROM projects").map_err(sql)?;
    let paths = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(sql)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sql)?;
    let own = paths
        .iter()
        .find(|(key, _)| key == &id.to_string())
        .map(|(_, p)| p.as_str())
        .unwrap_or("");
    if !own.is_empty() {
        return Ok(paths
            .iter()
            .filter(|(other, path)| {
                other != &id.to_string()
                    && other != &personal.to_string()
                    && !path.is_empty()
                    && Path::new(own) != Path::new(path)
                    && Path::new(own).starts_with(path)
            })
            .max_by_key(|(_, path)| path.len())
            .and_then(|(key, _)| Uuid::parse_str(key).ok()));
    }
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='sync_project_parents')",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if !exists {
        return Ok(None);
    }
    let parent: Option<String> = conn
        .query_row(
            "SELECT parent_id FROM sync_project_parents WHERE project_id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?
        .flatten();
    parent
        .map(|id| Uuid::parse_str(&id).map_err(|_| bad("Некорректная иерархия проекта")))
        .transpose()
}

pub fn export(conn: &Connection) -> Result<BTreeMap<String, Value>> {
    let records = export_local(conn)?;
    if records.len() > MAX_RECORDS || serde_json::to_vec(&records).unwrap().len() > LIMIT {
        return Err(bad(
            "База превышает лимит синхронизации: 50 000 записей / 64 MiB",
        ));
    }
    Ok(records)
}

fn export_local(conn: &Connection) -> Result<BTreeMap<String, Value>> {
    let mut records = BTreeMap::new();
    let mut statement = conn
        .prepare("SELECT id,json FROM projects ORDER BY id")
        .map_err(sql)?;
    for row in statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(sql)?
    {
        let (id, raw) = row.map_err(sql)?;
        let project: Project = parse(&raw)?;
        project.validate()?;
        records.insert(format!("project:{id}"), json!({"project":parse::<Value>(&raw)?,"parent_project_id":project_parent(conn,project.id)?}));
    }
    let mut statement = conn
        .prepare("SELECT project_id,id,json FROM tasks ORDER BY project_id,id")
        .map_err(sql)?;
    for row in statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql)?
    {
        let (project, id, raw) = row.map_err(sql)?;
        records.insert(format!("task:{project}/{id}"), parse(&raw)?);
    }
    for (table, key, column, kind, field) in [
        ("orders", "project_id", "ids", "order", "ids"),
        ("instruction_templates", "scope", "text", "template", "text"),
    ] {
        let mut statement = conn
            .prepare(&format!(
                "SELECT {key},{column} FROM {table} ORDER BY {key}"
            ))
            .map_err(sql)?;
        for row in statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(sql)?
        {
            let (id, raw) = row.map_err(sql)?;
            let value = if kind == "order" {
                parse::<Value>(&raw)?
            } else {
                Value::String(raw)
            };
            records.insert(format!("{kind}:{id}"), json!({field:value}));
        }
    }
    for (scope, value) in instructions::books(conn)? {
        records.insert(format!("template:{scope}"), value);
    }
    Ok(records)
}

pub fn prepare(root: &Path, expected: &str, remote: &Snapshot) -> Result<Pending> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (mut conn, _) = database::selected(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    schema(&tx)?;
    let database_id = identity(&tx, "database_id")?;
    let personal = identity(&tx, "personal_project_id")?;
    if remote.database_id.is_some_and(|id| id != database_id)
        || remote.personal_project_id.is_some_and(|id| id != personal)
    {
        return Err(bad(
            "Сервер содержит другую базу. Создайте отдельную базу с сервера",
        ));
    }
    let sid = remote.server_id.to_string();
    moves::check_upgrade(&tx, remote)?;
    if instructions::active(&tx)? && !remote.supports_instruction_modules() {
        return Err(bad("Обновите сервер: база содержит модули инструкций"));
    }
    if let Some(raw) = tx
        .query_row(
            "SELECT json FROM sync_pending WHERE server=?1",
            [&sid],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(sql)?
    {
        let pending: Pending = serde_json::from_str(&raw)
            .map_err(|_| bad("Повреждён сохранённый запрос синхронизации"))?;
        if !remote.supports_recurrence() {
            let captured = &pending.captured;
            let base_values = recurrence::from_baselines(&read_baselines(&tx, &sid)?);
            let remote_values = recurrence::from_remote(&remote.records);
            let live = export(&tx)?;
            require_recurrence_upgrade([captured, &base_values, &remote_values, &live])?;
            if pending.request.get("recurrence_bases").is_some() {
                return Err(recurrence_upgrade());
            }
        }
        return Ok(pending);
    }
    if remote.requires_instruction_modules {
        instructions::activate(&tx)?;
    }
    let received_moves = moves::receive(&tx, &sid, remote)?;
    let captured = export(&tx)?;
    let baselines = read_baselines(&tx, &sid)?;
    let base_values = recurrence::from_baselines(&baselines);
    let remote_values = recurrence::from_remote(&remote.records);
    if !remote.supports_recurrence() {
        require_recurrence_upgrade([&captured, &base_values, &remote_values])?;
    }
    let previous = recurrence::stored_conflicts(&tx, &sid)?;
    let families = family_index([&captured, &base_values, &remote_values], &previous, remote);
    let family_keys: BTreeSet<_> = families.0.values().flatten().collect();
    let remote_issues = recurrence_statuses(&remote.recurrence_issues);
    let protected = moves::protected(&tx, &sid, &captured)?;
    let mut changes = Vec::new();
    let mut fences = BTreeMap::new();
    for (id, keys) in &families.0 {
        if previous.contains_key(&format!("recurrence:{id}"))
            || keys
                .iter()
                .any(|key| previous.contains_key(key) || protected.contains(key))
            || remote_issues.contains_key(id.as_str())
        {
            continue;
        }
        if keys
            .iter()
            .all(|key| captured.get(key) == base_values.get(key))
        {
            continue;
        }
        fences.insert(id, recurrence::baseline_fence(keys, &baselines));
        let master = format!("task:{id}");
        for key in keys {
            if key == &master || captured.get(key) != base_values.get(key) {
                changes.push(change(key, &captured, &baselines));
            }
        }
    }
    let keys: BTreeSet<_> = captured.keys().chain(baselines.keys()).collect();
    for key in keys {
        if family_keys.contains(key) || previous.contains_key(key) || protected.contains(key) {
            continue;
        }
        if captured.get(key) != base_values.get(key)
            && !(baselines.get(key).is_none() && remote_values.get(key) == captured.get(key))
        {
            changes.push(change(key, &captured, &baselines));
        }
    }
    let mut request = json!({"request_id":Uuid::new_v4(),"database_id":database_id,"personal_project_id":personal,"changes":changes});
    if !fences.is_empty() {
        request["recurrence_bases"] = json!(fences);
    }
    if remote.supports_moves() {
        request["accepted_move_seq"] = json!(moves::cursor(&tx, &sid)?);
        moves::prepare(&tx, &sid, remote, &captured, &baselines, &mut request)?;
    }
    if instructions::active(&tx)? {
        request["requires_instruction_modules"] = json!(true);
    }
    let seed_frames = if request["move_v1"]["kind"] == "seed" {
        moves::seed_frames(&tx)?
    } else {
        Vec::new()
    };
    let pending = Pending {
        request,
        captured,
        seed_frames,
        received_moves,
    };
    let raw = serde_json::to_string(&pending).unwrap();
    if serde_json::to_vec(&pending.request).unwrap().len() > LIMIT {
        return Err(bad("Запрос превышает 64 MiB"));
    }
    tx.execute(
        "INSERT INTO sync_pending(server,json) VALUES(?1,?2)",
        params![sid, raw],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(pending)
}

fn recurrence_upgrade() -> ApiError {
    bad("Сервер не поддерживает безопасную синхронизацию повторов. Обновите сервер")
}

fn require_recurrence_upgrade<'a>(
    layers: impl IntoIterator<Item = &'a recurrence::Values>,
) -> Result<()> {
    if layers.into_iter().any(|values| {
        values.iter().any(|(key, value)| {
            key.starts_with("task:")
                && [RECURRENCE_KEY, RECURRENCE_OCCURRENCE_KEY]
                    .iter()
                    .any(|marker| !value["extensions"][*marker].is_null())
        })
    }) {
        return Err(recurrence_upgrade());
    }
    Ok(())
}

fn recurrence_statuses(items: &[Value]) -> BTreeMap<&str, &Value> {
    items
        .iter()
        .filter_map(|item| Some((item["id"].as_str()?, item)))
        .collect()
}

fn family_index<'a>(
    layers: impl IntoIterator<Item = &'a recurrence::Values>,
    previous: &BTreeMap<String, Value>,
    snapshot: &Snapshot,
) -> recurrence::Families {
    let mut families = recurrence::Families::default();
    for values in layers {
        for (key, value) in values {
            families.include(key, value);
        }
    }
    for key in previous.keys() {
        if let Some(id) = key.strip_prefix("recurrence:") {
            families.ensure(id);
        }
    }
    for group in snapshot
        .recurrence_conflicts
        .iter()
        .chain(&snapshot.recurrence_issues)
    {
        if let Some(id) = group["id"].as_str() {
            families.ensure(id);
        }
    }
    families
}

fn change(key: &str, local: &recurrence::Values, baselines: &recurrence::Revisions) -> Value {
    let (kind, id) = key.split_once(':').unwrap();
    let value = local.get(key);
    let revision = baselines
        .get(key)
        .map(|(revision, _)| *revision)
        .unwrap_or(0);
    json!({"kind":kind,"id":id,"base_revision":revision,"value":value})
}

fn read_baselines(conn: &Connection, sid: &str) -> Result<recurrence::Revisions> {
    let mut baselines = BTreeMap::new();
    let mut stmt = conn
        .prepare("SELECT kind,id,revision,value FROM sync_baselines WHERE server=?1")
        .map_err(sql)?;
    for row in stmt
        .query_map([sid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? as u64,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(sql)?
    {
        let (kind, id, revision, raw) = row.map_err(sql)?;
        baselines.insert(format!("{kind}:{id}"), (revision, parse::<Value>(&raw)?));
    }
    Ok(baselines)
}

// Keep the full portable JSON, including the optional outcome introduced by
// newer desktop versions, while validating the stable Task DTO on older builds.
fn portable_task(value: &Value) -> Result<Task> {
    if serde_json::to_vec(value).unwrap().len() > 262144 {
        return Err(bad("Запись задачи превышает 256 KiB"));
    }
    let mut portable = value.clone();
    if let Some(outcome) = portable
        .as_object_mut()
        .and_then(|object| object.remove("outcome"))
        && outcome.as_str().is_none_or(|text| text.len() > 65536)
    {
        return Err(bad("Некорректный итог задачи"));
    }
    let task: Task = decode(portable)?;
    task.validate()?;
    Ok(task)
}
fn validate_record(record: &Record) -> Result<()> {
    if record.revision == 0
        || record.revision > i64::MAX as u64
        || record.deleted != record.value.is_null()
    {
        return Err(bad("Некорректная запись сервера"));
    }
    match record.kind.as_str() {
        "project" => {
            let id = Uuid::parse_str(&record.id).map_err(|_| bad("Некорректный проект"))?;
            if !record.deleted {
                let p: Project = decode(record.value["project"].clone())?;
                p.validate()?;
                if p.id != id {
                    return Err(bad("ID проекта не совпадает"));
                }
                if !record.value["parent_project_id"].is_null() {
                    let _: Uuid = decode(record.value["parent_project_id"].clone())?;
                }
            }
        }
        "task" => {
            let (project, id) = record
                .id
                .split_once('/')
                .ok_or_else(|| bad("Некорректный ID задачи"))?;
            let p = Uuid::parse_str(project).map_err(|_| bad("Некорректный проект"))?;
            let i = Uuid::parse_str(id).map_err(|_| bad("Некорректная задача"))?;
            if !record.deleted {
                let t = portable_task(&record.value)?;
                if t.project_id != p || t.id != i {
                    return Err(bad("ID задачи не совпадает"));
                }
            }
        }
        "order" => {
            let _: Uuid = Uuid::parse_str(&record.id).map_err(|_| bad("Некорректный порядок"))?;
            if !record.deleted {
                let ids: Vec<Uuid> = decode(record.value["ids"].clone())?;
                if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
                    return Err(bad("Повторяющийся порядок"));
                }
            }
        }
        "template" => {
            if record.id != "global" {
                let _: Uuid =
                    Uuid::parse_str(&record.id).map_err(|_| bad("Некорректный шаблон"))?;
            }
            if !record.deleted {
                let doc: TemplateRecord = decode(record.value.clone())?;
                instruction_modules::validate_for_scope(&record.id, &doc)?;
            }
        }
        _ => return Err(bad("Неизвестный тип записи")),
    }
    Ok(())
}
pub fn validate_snapshot(snapshot: &Snapshot) -> Result<()> {
    if snapshot.database_id.is_some() != snapshot.personal_project_id.is_some() {
        return Err(bad(
            "Идентификаторы базы и личного проекта должны присутствовать вместе",
        ));
    }
    if snapshot.records.len() > MAX_RECORDS || serde_json::to_vec(snapshot).unwrap().len() > LIMIT {
        return Err(bad("Снимок превышает лимит"));
    }
    let mut keys = HashSet::new();
    for record in &snapshot.records {
        validate_record(record)?;
        if record.revision > snapshot.revision {
            return Err(bad("Ревизия записи превышает ревизию снимка"));
        }
        if !keys.insert(record.key()) {
            return Err(bad("Повторяющийся ID записи"));
        }
    }
    if snapshot.requires_instruction_modules && !snapshot.supports_instruction_modules()
        || !snapshot.requires_instruction_modules
            && snapshot
                .records
                .iter()
                .any(|r| r.kind == "template" && !r.deleted && modular(Some(&r.value)))
    {
        return Err(bad("Некорректная версия синхронизации модулей инструкций"));
    }
    if let Some(personal) = snapshot.personal_project_id {
        let records = snapshot
            .records
            .iter()
            .filter(|r| !r.deleted)
            .map(|r| (r.key(), r.value.clone()))
            .collect();
        validate_graph(&records, personal)?;
    } else if !snapshot.records.is_empty() || snapshot.database_id.is_some() {
        return Err(bad("Снимок не содержит личного проекта"));
    }
    moves::validate_metadata(snapshot)?;
    Ok(())
}
fn validate_graph(records: &BTreeMap<String, Value>, personal: Uuid) -> Result<()> {
    let mut projects = BTreeMap::new();
    let mut tasks = BTreeMap::new();
    for (key, value) in records {
        let (kind, id) = key
            .split_once(':')
            .ok_or_else(|| bad("Некорректная запись"))?;
        if kind == "project" {
            let project: Project = decode(value["project"].clone())?;
            project.validate()?;
            if project.id.to_string() != id {
                return Err(bad("ID проекта не совпадает"));
            }
            let parent: Option<Uuid> = decode(value["parent_project_id"].clone())?;
            projects.insert(project.id, parent);
        }
        if kind == "task" {
            let task = portable_task(value)?;
            if format!("{}/{}", task.project_id, task.id) != id {
                return Err(bad("ID задачи не совпадает"));
            }
            tasks.insert((task.project_id, task.id), task);
        }
    }
    if projects.get(&personal) != Some(&None) {
        return Err(bad("Личный проект отсутствует или имеет родителя"));
    }
    for (id, parent) in &projects {
        let mut visited = HashSet::from([*id]);
        let mut next = *parent;
        while let Some(p) = next {
            if !visited.insert(p) {
                return Err(bad("Цикл иерархии проектов"));
            }
            next = *projects
                .get(&p)
                .ok_or_else(|| bad("Родительский проект отсутствует"))?;
        }
    }
    for ((project, id), task) in &tasks {
        if !projects.contains_key(project) {
            return Err(bad("Проект задачи отсутствует"));
        }
        let mut visited = HashSet::from([*id]);
        let mut next = task.parent_task_id;
        while let Some(p) = next {
            if !visited.insert(p) {
                return Err(bad("Цикл подзадач"));
            }
            next = tasks
                .get(&(*project, p))
                .ok_or_else(|| bad("Родительская задача отсутствует"))?
                .parent_task_id;
        }
    }
    for (key, value) in records {
        let (kind, id) = key.split_once(':').unwrap();
        if kind == "order" {
            let project = Uuid::parse_str(id).map_err(|_| bad("Некорректный порядок"))?;
            if !projects.contains_key(&project) {
                return Err(bad("Проект порядка отсутствует"));
            }
            let ids: Vec<Uuid> = decode(value["ids"].clone())?;
            let mut unique = HashSet::new();
            for task in ids {
                if !unique.insert(task) || !tasks.contains_key(&(project, task)) {
                    return Err(bad("Порядок содержит отсутствующую или повторную задачу"));
                }
            }
        }
        if kind == "template"
            && id != "global"
            && !projects.contains_key(&Uuid::parse_str(id).map_err(|_| bad("Некорректный шаблон"))?)
        {
            return Err(bad("Проект шаблона отсутствует"));
        }
    }
    Ok(())
}
fn remove_record(conn: &Connection, kind: &str, id: &str) -> Result<()> {
    match kind {
        "project" => {
            conn.execute("DELETE FROM sync_project_parents WHERE project_id=?1", [id])
                .map_err(sql)?;
            conn.execute("DELETE FROM pending_imports WHERE project_id=?1", [id])
                .map_err(sql)?;
            conn.execute("DELETE FROM instruction_files WHERE project_id=?1", [id])
                .map_err(sql)?;
            conn.execute("DELETE FROM projects WHERE id=?1", [id])
                .map_err(sql)?;
        }
        "task" => {
            let (project, id) = id
                .split_once('/')
                .ok_or_else(|| bad("Некорректный ID задачи"))?;
            conn.execute(
                "DELETE FROM tasks WHERE project_id=?1 AND id=?2",
                params![project, id],
            )
            .map_err(sql)?;
        }
        "order" => {
            conn.execute("DELETE FROM orders WHERE project_id=?1", [id])
                .map_err(sql)?;
        }
        "template" => instructions::remove(conn, id)?,
        _ => return Err(bad("Неизвестный тип записи")),
    }
    Ok(())
}
fn apply_record(conn: &Connection, record: &Record) -> Result<()> {
    validate_record(record)?;
    if record.deleted {
        return remove_record(conn, &record.kind, &record.id);
    }
    match record.kind.as_str() {
        "project" => {
            let p: Project = decode(record.value["project"].clone())?;
            conn.execute("INSERT INTO projects(id,json,path,connected_at) VALUES(?1,?2,'',?3) ON CONFLICT(id) DO UPDATE SET json=excluded.json",params![record.id,encode(&record.value["project"])?,p.created_at]).map_err(sql)?;
            conn.execute("INSERT INTO sync_project_parents(project_id,parent_id) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET parent_id=excluded.parent_id",params![record.id,record.value["parent_project_id"].as_str()]).map_err(sql)?;
        }
        "task" => {
            let (project, id) = record.id.split_once('/').unwrap();
            let raw = encode(&record.value)?;
            conn.execute("INSERT INTO tasks(project_id,id,json,etag) VALUES(?1,?2,?3,?4) ON CONFLICT(project_id,id) DO UPDATE SET json=excluded.json,etag=excluded.etag",params![project,id,raw,hash(raw.as_bytes())]).map_err(sql)?;
        }
        "order" => {
            conn.execute("INSERT INTO orders(project_id,ids) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET ids=excluded.ids",params![record.id,encode(&record.value["ids"])?]).map_err(sql)?;
        }
        "template" => instructions::import(conn, &record.id, &decode(record.value.clone())?)?,
        _ => unreachable!(),
    }
    Ok(())
}
fn base(conn: &Connection, sid: &str, record: &Record) -> Result<()> {
    conn.execute("INSERT INTO sync_baselines(server,kind,id,revision,value) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(server,kind,id) DO UPDATE SET revision=excluded.revision,value=excluded.value",params![sid,record.kind,record.id,record.revision as i64,serde_json::to_string(&record.value).unwrap()]).map_err(sql)?;
    Ok(())
}
fn clear_record_conflict(conn: &Connection, sid: &str, kind: &str, id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
        params![sid, kind, id],
    )
    .map_err(sql)?;
    Ok(())
}
fn record_baseline(
    conn: &Connection,
    sid: &str,
    kind: &str,
    id: &str,
    remote: Option<&Record>,
) -> Result<()> {
    if let Some(record) = remote {
        return base(conn, sid, record);
    }
    conn.execute(
        "DELETE FROM sync_baselines WHERE server=?1 AND kind=?2 AND id=?3",
        params![sid, kind, id],
    )
    .map_err(sql)?;
    Ok(())
}
fn save_record_conflict(conn: &Connection, sid: &str, value: &Value) -> Result<()> {
    retain_conflict(conn, value)?;
    conn.execute("INSERT INTO sync_conflicts(server,kind,id,json) VALUES(?1,?2,?3,?4) ON CONFLICT(server,kind,id) DO UPDATE SET json=excluded.json",
        params![sid,value["kind"].as_str(),value["id"].as_str(),encode(value)?]).map_err(sql)?;
    Ok(())
}
fn retain_conflict(conn: &Connection, value: &Value) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_conflict_history(id,json) VALUES(?1,?2)",
        params![Uuid::new_v4().to_string(), encode(value)?],
    )
    .map_err(sql)?;
    Ok(())
}
fn record_conflict(
    key: &str,
    remote: Option<&Record>,
    local: Option<&Value>,
    captured: Option<&Value>,
    reason: Option<&str>,
) -> Value {
    let (kind, id) = key.split_once(':').unwrap();
    json!({
        "kind":kind,"id":id,"local":local,"remote":remote,
        "captured":captured,"reason":reason,"detected_at":now()
    })
}

fn modular(value: Option<&Value>) -> bool {
    value.is_some_and(|value| value["format"] == "modules/1")
}

pub fn finish(
    root: &Path,
    expected: &str,
    pending: &Pending,
    snapshot: &Snapshot,
) -> Result<Value> {
    validate_snapshot(snapshot)?;
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (mut conn, _) = database::selected(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    schema(&tx)?;
    if Some(identity(&tx, "database_id")?) != snapshot.database_id
        || Some(identity(&tx, "personal_project_id")?) != snapshot.personal_project_id
    {
        return Err(bad("Сервер ответил другой базой"));
    }
    let sid = snapshot.server_id.to_string();
    let saved: String = tx
        .query_row(
            "SELECT json FROM sync_pending WHERE server=?1",
            [&sid],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let saved: Pending = serde_json::from_str(&saved).map_err(|_| bad("Повреждён запрос"))?;
    if saved.request != pending.request {
        return Err(bad("Незавершённый запрос изменился"));
    }
    if snapshot.requires_instruction_modules {
        instructions::activate(&tx)?;
    } else if saved.request["requires_instruction_modules"] == true
        && !matches!(
            snapshot.move_result["status"].as_str(),
            Some("stale" | "conflict")
        )
    {
        return Err(bad("Сервер не подтвердил версию синхронизации инструкций"));
    }
    let mut more_modules = instructions::active(&tx)? && !snapshot.requires_instruction_modules;
    if let Some(received) = moves::finish_special(&tx, &sid, &saved, snapshot)? {
        tx.execute("DELETE FROM sync_pending WHERE server=?1", [&sid])
            .map_err(sql)?;
        let count = moves::conflict_count(&tx, &sid)?;
        let more_moves = moves::ready(&tx, &sid)?;
        tx.commit().map_err(sql)?;
        return Ok(
            json!({"received":received+saved.received_moves,"conflicts":count,"revision":snapshot.revision,
                "more_moves":more_moves,"more_modules":more_modules}),
        );
    }
    let captured = &saved.captured;
    let current = export(&tx)?;
    let protected = moves::protected(&tx, &sid, &current)?;
    let remote_values = recurrence::from_remote(&snapshot.records);
    let baselines = read_baselines(&tx, &sid)?;
    let base_values = recurrence::from_baselines(&baselines);
    let previous = recurrence::stored_conflicts(&tx, &sid)?;
    let families = family_index(
        [&current, captured, &base_values, &remote_values],
        &previous,
        snapshot,
    );
    let family_keys: BTreeSet<_> = families.0.values().flatten().collect();
    let remote_records: BTreeMap<_, _> = snapshot.records.iter().map(|r| (r.key(), r)).collect();
    let refused_records: BTreeMap<_, _> = snapshot
        .conflicts
        .iter()
        .filter_map(|c| {
            let key = format!("{}:{}", c["kind"].as_str()?, c["id"].as_str()?);
            Some((key, c["reason"].as_str()))
        })
        .collect();
    let remote_issues = recurrence_statuses(&snapshot.recurrence_issues);
    let refused_families = recurrence_statuses(&snapshot.recurrence_conflicts);
    let mut changed = 0;
    let mut actions = vec![];
    let mut merged = current.clone();
    let mut group_actions = Vec::new();
    if instructions::active(&tx)?
        && current.iter().any(|(key, value)| {
            key.starts_with("template:")
                && captured.get(key) != Some(value)
                && !remote_records.contains_key(key)
        })
    {
        more_modules = true;
    }
    for (id, keys) in &families.0 {
        if keys.iter().any(|key| protected.contains(key)) {
            continue;
        }
        let live = recurrence::projection(keys, &current);
        let sent = recurrence::projection(keys, captured);
        let remote = recurrence::projection(keys, &remote_values);
        let prior = previous.get(&format!("recurrence:{id}"));
        let issue = remote_issues.get(id.as_str()).copied();
        let refused = refused_families.get(id.as_str()).copied();
        let legacy = keys
            .iter()
            .any(|key| refused_records.contains_key(key) || previous.contains_key(key));
        let competing_edit = live != sent && sent != remote;
        if issue.is_some()
            || live != remote && (refused.is_some() || prior.is_some() || legacy || competing_edit)
        {
            let mut conflict = recurrence::conflict(
                id,
                &live,
                recurrence::remote_family(keys, &remote_records),
                &sent,
                &recurrence::projection(keys, &base_values),
            );
            conflict["reason"] = issue
                .or(refused)
                .map(|row| row["reason"].clone())
                .unwrap_or_else(|| json!("concurrent_family"));
            conflict["blocked"] = json!(issue.is_some());
            recurrence::save(&tx, &sid, conflict, prior)?;
            if legacy {
                for key in keys {
                    tx.execute(
                        "DELETE FROM sync_conflicts WHERE server=?1 AND kind='task' AND id=?2",
                        params![sid, key.strip_prefix("task:").unwrap()],
                    )
                    .map_err(sql)?;
                }
            }
        } else {
            if refused.is_some() && sent != remote {
                let mut conflict = recurrence::conflict(
                    id,
                    &live,
                    recurrence::remote_family(keys, &remote_records),
                    &sent,
                    &recurrence::projection(keys, &base_values),
                );
                conflict["reason"] = refused.map(|row| row["reason"].clone()).unwrap_or_default();
                conflict["detected_at"] = json!(now());
                retain_conflict(&tx, &conflict)?;
            }
            if prior.is_some() || legacy {
                recurrence::clear(&tx, &sid, id, keys)?;
            }
            if live == sent && live != remote {
                for key in keys {
                    merged.remove(key);
                }
                merged.extend(remote);
                group_actions.push((
                    recurrence::conflict(
                        id,
                        &live,
                        recurrence::remote_family(keys, &remote_records),
                        &sent,
                        &recurrence::projection(keys, &base_values),
                    ),
                    recurrence::actions(keys, &current, &merged),
                ));
            }
        }
    }
    let admitted = moves::admitted(snapshot);
    let submitted: BTreeMap<_, _> = saved.request["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            Some((
                (row["kind"].as_str()?, row["id"].as_str()?),
                row.get("value")?,
            ))
        })
        .collect();
    for record in &snapshot.records {
        let key = record.key();
        if !protected.contains(&key) || admitted.contains(&(key, record.revision)) {
            base(&tx, &sid, record)?;
        }
    }
    let ordinary_keys: BTreeSet<_> = remote_records
        .keys()
        .chain(refused_records.keys())
        .chain(previous.keys())
        .filter(|key| {
            !family_keys.contains(key)
                && !protected.contains(*key)
                && !key.starts_with("recurrence:")
                && !key.starts_with("move:")
        })
        .collect();
    for key in ordinary_keys {
        let (kind, id) = key.split_once(':').unwrap();
        let refusal = refused_records.get(key);
        let prior = previous.get(key);
        let record = remote_records.get(key).copied();
        let local = current.get(key);
        let sent = captured.get(key);
        let remote = remote_values.get(key);
        let reason = refusal
            .copied()
            .flatten()
            .or_else(|| prior.and_then(|row| row["reason"].as_str()));
        if record.is_none() {
            record_baseline(&tx, &sid, kind, id, None)?;
        }
        if kind == "template"
            && instructions::active(&tx)?
            && refusal.is_none()
            && prior.is_none()
            && local != sent
            && (remote == sent || remote == base_values.get(key))
        {
            more_modules = true;
            continue;
        }
        let template_downgrade =
            kind == "template" && modular(local) && remote.is_some() && !modular(remote);
        if local != sent
            && refusal.is_none()
            && prior.is_none()
            && !template_downgrade
            && record.is_some_and(|record| match submitted.get(&(kind, id)) {
                Some(value) => {
                    remote == sent
                        && *value == &record.value
                        && admitted.contains(&(key.clone(), record.revision))
                }
                None => baselines.get(key).is_some_and(|(revision, value)| {
                    *revision == record.revision && value == &record.value
                }),
            })
        {
            continue;
        }
        if local != remote
            && (template_downgrade || refusal.is_some() || prior.is_some() || local != sent)
        {
            let archived_sent = if refusal.is_some() {
                sent
            } else {
                prior.and_then(|row| row.get("captured")).or(sent)
            };
            let conflict = record_conflict(key, record, local, archived_sent, reason);
            if prior.is_none_or(|row| {
                ["local", "remote", "captured", "reason"]
                    .iter()
                    .any(|field| row[*field] != conflict[*field])
            }) {
                save_record_conflict(&tx, &sid, &conflict)?;
            }
            continue;
        }
        if refusal.is_some() && sent != remote {
            retain_conflict(&tx, &record_conflict(key, record, local, sent, reason))?;
        }
        if let Some(record) = record.filter(|_| local != remote) {
            actions.push(record.clone());
            if record.deleted {
                merged.remove(key);
            } else {
                merged.insert(key.clone(), record.value.clone());
            }
        }
        clear_record_conflict(&tx, &sid, kind, id)?;
    }
    let personal = identity(&tx, "personal_project_id")?;
    let mut valid = validate_graph(&merged, personal).is_ok();
    if valid {
        tx.execute_batch("SAVEPOINT sync_apply").map_err(sql)?;
        let mut writes: Vec<_> = actions
            .iter()
            .chain(group_actions.iter().flat_map(|(_, members)| members))
            .collect();
        writes.sort_by_key(|record| {
            let rank = match record.kind.as_str() {
                "project" => 0,
                "task" => 1,
                "order" => 2,
                _ => 3,
            };
            if record.deleted { 7 - rank } else { rank }
        });
        for record in &writes {
            apply_record(&tx, record)?;
        }
        valid = validate_graph(&export(&tx)?, personal).is_ok();
        if valid {
            tx.execute_batch("RELEASE sync_apply").map_err(sql)?;
            changed = writes.len();
        } else {
            tx.execute_batch("ROLLBACK TO sync_apply; RELEASE sync_apply")
                .map_err(sql)?;
        }
    }
    if !valid {
        for record in &actions {
            let key = record.key();
            let conflict = record_conflict(
                &key,
                Some(record),
                current.get(&key),
                captured.get(&key),
                Some("dependent_records"),
            );
            save_record_conflict(&tx, &sid, &conflict)?;
        }
        for (mut conflict, _) in group_actions {
            conflict["reason"] = json!("dependent_records");
            recurrence::save(&tx, &sid, conflict, None)?;
        }
    }
    tx.execute("DELETE FROM sync_pending WHERE server=?1", [&sid])
        .map_err(sql)?;
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM sync_conflicts WHERE server=?1",
            [&sid],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let more_moves = moves::ready(&tx, &sid)?;
    tx.commit().map_err(sql)?;
    Ok(
        json!({"received":changed+saved.received_moves,"conflicts":count,"revision":snapshot.revision,
            "more_moves":more_moves,"more_modules":more_modules}),
    )
}
pub fn conflicts(root: &Path, expected: &str, server: Uuid) -> Result<Vec<Value>> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    schema(&conn)?;
    let mut stmt = conn
        .prepare("SELECT json FROM sync_conflicts WHERE server=?1 ORDER BY kind,id")
        .map_err(sql)?;
    let rows = stmt
        .query_map([server.to_string()], |r| r.get::<_, String>(0))
        .map_err(sql)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sql)?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let current = export_local(&conn)?;
    rows.into_iter()
        .map(|raw| {
            let mut value: Value = parse(&raw)?;
            let key = format!(
                "{}:{}",
                value["kind"].as_str().unwrap_or(""),
                value["id"].as_str().unwrap_or("")
            );
            value["local"] = if value["kind"] == moves::CONFLICT_KIND {
                json!(moves::live_view(&current, &value)?)
            } else if value["kind"] == recurrence::KIND {
                let id = value["id"]
                    .as_str()
                    .ok_or_else(|| bad("Повреждён конфликт повтора"))?;
                let keys = saved_family_keys(id, &current, &value)?;
                json!(recurrence::projection(&keys, &current))
            } else {
                current.get(&key).cloned().unwrap_or(Value::Null)
            };
            Ok(value)
        })
        .collect()
}

pub fn has_conflicts(root: &Path, expected: &str, server: Uuid) -> Result<bool> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    schema(&conn)?;
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_conflicts WHERE server=?1)",
        [server.to_string()],
        |row| row.get(0),
    )
    .map_err(sql)
}

pub fn conflict_archive_page(root: &Path, expected: &str, before: Option<i64>) -> Result<Value> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    schema(&conn)?;
    let mut stmt = conn
        .prepare("SELECT rowid,id,json FROM sync_conflict_history WHERE (?1 IS NULL OR rowid < ?1) ORDER BY rowid DESC LIMIT 11")
        .map_err(sql)?;
    let mut rows = stmt
        .query_map([before], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sql)?;
    let next = if rows.len() > 10 {
        rows.pop();
        rows.last().map(|row| row.0.to_string())
    } else {
        None
    };
    let entries = rows
        .into_iter()
        .map(|(_, id, raw)| {
            let mut value: Value = parse(&raw)?;
            value["archive_id"] = json!(id);
            Ok(value)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"archive":entries,"next_archive":next}))
}

pub fn conflict_archive(root: &Path, expected: &str) -> Result<Vec<Value>> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    schema(&conn)?;
    let mut stmt = conn
        .prepare("SELECT id,json FROM sync_conflict_history ORDER BY rowid DESC")
        .map_err(sql)?;
    stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(sql)?
        .map(|row| {
            let (id, raw) = row.map_err(sql)?;
            let mut value: Value = parse(&raw)?;
            value["archive_id"] = json!(id);
            Ok(value)
        })
        .collect()
}

pub fn conflict_hash(conflict: &Value) -> String {
    if conflict["kind"] == moves::CONFLICT_KIND {
        return moves::conflict_hash(conflict);
    }
    let data = json!({"local":conflict["local"],"remote":conflict["remote"],"blocked":conflict["blocked"]});
    hash(serde_json::to_string(&data).unwrap().as_bytes())
}

fn saved_family_keys(
    id: &str,
    live: &recurrence::Values,
    saved: &Value,
) -> Result<BTreeSet<String>> {
    let mut families = recurrence::Families::default();
    for (key, value) in live {
        families.include(key, value);
    }
    let keys = families.ensure(id);
    for value in [
        &saved["local"],
        &saved["captured"],
        &saved["base"],
        &saved["remote"]["value"],
    ] {
        if let Some(fields) = value.as_object() {
            keys.extend(fields.keys().cloned());
        }
    }
    let rows: Vec<Record> = decode(saved["remote"]["records"].clone())?;
    keys.extend(rows.iter().map(Record::key));
    Ok(std::mem::take(keys))
}

fn check_pending_resolution(conn: &Connection, sid: &str) -> Result<()> {
    let pending: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_pending WHERE server=?1)",
            [sid],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if pending {
        return Err(bad(
            "Завершите ожидающую синхронизацию перед выбором версии",
        ));
    }
    Ok(())
}

/// Refresh a conflict before a user chooses; stale selections never overwrite newer server data.
pub fn refresh_conflict(
    root: &Path,
    expected: &str,
    snapshot: &Snapshot,
    kind: &str,
    id: &str,
) -> Result<bool> {
    validate_snapshot(snapshot)?;
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (mut conn, _) = database::selected(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    schema(&tx)?;
    if Some(identity(&tx, "database_id")?) != snapshot.database_id {
        return Err(bad("Сервер содержит другую базу"));
    }
    let sid = snapshot.server_id.to_string();
    check_pending_resolution(&tx, &sid)?;
    if kind == moves::CONFLICT_KIND {
        let changed = moves::refresh(&tx, &sid, id, snapshot)?;
        tx.commit().map_err(sql)?;
        return Ok(changed);
    }
    if snapshot.supports_moves() && moves::cursor(&tx, &sid)? < snapshot.move_seq {
        moves::receive(&tx, &sid, snapshot)?;
        tx.commit().map_err(sql)?;
        return Ok(true);
    }
    moves::check_record_resolution(&tx, &sid, kind, id)?;
    let raw: String = tx
        .query_row(
            "SELECT json FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
            params![sid, kind, id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let mut saved: Value = parse(&raw)?;
    if kind == recurrence::KIND {
        if !snapshot.supports_recurrence() {
            return Err(recurrence_upgrade());
        }
        let current = export(&tx)?;
        let mut keys = saved_family_keys(id, &current, &saved)?;
        let records = snapshot.records.iter().map(|r| (r.key(), r)).collect();
        let remote_values = recurrence::from_remote(&snapshot.records);
        let mut families = family_index([&remote_values], &BTreeMap::new(), snapshot);
        keys.append(families.ensure(id));
        let fresh = recurrence::remote_family(&keys, &records);
        let issue = snapshot
            .recurrence_issues
            .iter()
            .find(|row| row["id"] == id);
        if saved["remote"] == fresh
            && saved["blocked"].as_bool().unwrap_or(false) == issue.is_some()
        {
            return Ok(false);
        }
        if let Some(issue) = issue {
            saved["reason"] = issue["reason"].clone();
        }
        saved["blocked"] = json!(issue.is_some());
        saved["remote"] = fresh;
        saved["local"] = json!(recurrence::projection(&keys, &current));
        recurrence::save(&tx, &sid, saved.clone(), None)?;
        for record in decode::<Vec<Record>>(saved["remote"]["records"].clone())? {
            base(&tx, &sid, &record)?;
        }
        tx.commit().map_err(sql)?;
        return Ok(true);
    }
    let fresh = snapshot
        .records
        .iter()
        .find(|r| r.kind == kind && r.id == id);
    if saved["remote"] == json!(fresh) {
        return Ok(false);
    }
    let live = export(&tx)?;
    saved["local"] = json!(live.get(&format!("{kind}:{id}")));
    saved["remote"] = json!(fresh);
    saved["detected_at"] = json!(now());
    save_record_conflict(&tx, &sid, &saved)?;
    record_baseline(&tx, &sid, kind, id, fresh)?;
    tx.commit().map_err(sql)?;
    Ok(true)
}
#[cfg(test)]
fn resolve(
    root: &Path,
    expected: &str,
    server: Uuid,
    kind: &str,
    id: &str,
    expected_local: &str,
    choice: &str,
) -> Result<()> {
    resolve_with_confirmation(
        root,
        expected,
        server,
        kind,
        id,
        expected_local,
        choice,
        false,
    )
}

pub fn resolve_with_confirmation(
    root: &Path,
    expected: &str,
    server: Uuid,
    kind: &str,
    id: &str,
    expected_local: &str,
    choice: &str,
    confirm: bool,
) -> Result<()> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (mut conn, _) = database::selected(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    schema(&tx)?;
    let sid = server.to_string();
    check_pending_resolution(&tx, &sid)?;
    let raw: String = tx
        .query_row(
            "SELECT json FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
            params![sid, kind, id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let mut value: Value = parse(&raw)?;
    if kind == moves::CONFLICT_KIND {
        moves::resolve(&tx, &sid, id, expected_local, choice, confirm, value)?;
        return tx.commit().map_err(sql);
    }
    moves::check_record_resolution(&tx, &sid, kind, id)?;
    if kind == recurrence::KIND {
        if value["blocked"] == true {
            return Err(bad(
                "Серверная история повтора требует проверки перед разрешением конфликта",
            ));
        }
        let current = export(&tx)?;
        let keys = saved_family_keys(id, &current, &value)?;
        let local = recurrence::projection(&keys, &current);
        value["local"] = json!(local);
        if conflict_hash(&value) != expected_local {
            return Err(bad("Версии повтора изменились. Обновите конфликт"));
        }
        let remote = decode::<recurrence::Values>(value["remote"]["value"].clone())?;
        let records = decode::<Vec<Record>>(value["remote"]["records"].clone())?;
        let chosen = match choice {
            "server" => remote,
            "local" => recurrence::prefer_local(id, &local, &remote, &records)?,
            _ => return Err(bad("Выберите локальную или серверную версию")),
        };
        value["resolution"] = json!(choice);
        value["detected_at"] = json!(now());
        retain_conflict(&tx, &value)?;
        for record in recurrence::actions(&keys, &local, &chosen) {
            apply_record(&tx, &record)?;
        }
        validate_graph(&export(&tx)?, identity(&tx, "personal_project_id")?)?;
        for record in records {
            base(&tx, &sid, &record)?;
        }
        recurrence::clear(&tx, &sid, id, &keys)?;
        return tx.commit().map_err(sql);
    }
    let remote: Option<Record> = decode(value["remote"].clone())?;
    let key = format!("{kind}:{id}");
    let mut current = export(&tx)?;
    value["local"] = json!(current.get(&key));
    if conflict_hash(&value) != expected_local {
        return Err(bad("Версии записи изменились. Обновите конфликт"));
    }
    let personal = identity(&tx, "personal_project_id")?;
    match choice {
        "server" => {
            let mut selected = remote.clone();
            if let Some(record) = selected.as_mut().filter(|record| {
                kind == "template"
                    && !record.deleted
                    && modular(current.get(&key))
                    && !modular(Some(&record.value))
            }) {
                let TemplateRecord::Legacy { text } = decode(record.value.clone())? else {
                    return Err(bad("Некорректный прежний шаблон"));
                };
                let book = instruction_modules::InstructionBook::from_legacy(Some(text));
                let value = if id == "global" {
                    instruction_modules::InstructionValue::Global { book }
                } else {
                    instruction_modules::InstructionValue::Project {
                        mode: instruction_modules::InstructionMode::Own,
                        own: Some(book),
                        protected: false,
                    }
                };
                record.value = json!(TemplateRecord::Structured {
                    format: instruction_modules::InstructionFormat::ModulesV1,
                    value,
                });
            }
            if let Some(record) = selected.as_ref().filter(|r| !r.deleted) {
                current.insert(key, record.value.clone());
            } else {
                current.remove(&key);
            }
            validate_graph(&current, personal)?;
            if let Some(record) = &selected {
                apply_record(&tx, record)?;
            } else {
                remove_record(&tx, kind, id)?;
            }
        }
        "local" => {}
        _ => return Err(bad("Выберите локальную или серверную версию")),
    }
    validate_graph(&export(&tx)?, personal)?;
    value["resolution"] = json!(choice);
    value["detected_at"] = json!(now());
    retain_conflict(&tx, &value)?;
    record_baseline(&tx, &sid, kind, id, remote.as_ref())?;
    clear_record_conflict(&tx, &sid, kind, id)?;
    tx.commit().map_err(sql)
}

/// Build a new database without activating it. Existing files are never replaced.
pub fn restore_file(root: &Path, expected: &str, path: &Path, snapshot: &Snapshot) -> Result<()> {
    validate_snapshot(snapshot)?;
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let db = snapshot
        .database_id
        .ok_or_else(|| bad("Сервер ещё не содержит базы"))?;
    let personal = snapshot
        .personal_project_id
        .ok_or_else(|| bad("Сервер не вернул личный проект"))?;
    database::restore_from_records(path, db, personal, |conn| {
        schema(conn)?;
        if snapshot.requires_instruction_modules {
            instructions::activate(conn)?;
        }
        let mut records = snapshot.records.clone();
        records.sort_by_key(|r| match r.kind.as_str() {
            "project" => 0,
            "task" => 1,
            "order" => 2,
            _ => 3,
        });
        for record in &records {
            if !record.deleted {
                apply_record(conn, record)?;
            }
            base(conn, &snapshot.server_id.to_string(), record)?;
        }
        moves::restore(conn, snapshot)?;
        Ok(())
    })
}

#[cfg(test)]
#[path = "../../../../../tests/rust/storage/unit/sync_tests.rs"]
mod tests;
