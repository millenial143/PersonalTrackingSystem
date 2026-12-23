//! Owner-only record synchronization. Network I/O is deliberately outside these locks.
use super::*;
use std::collections::BTreeMap;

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
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub server_id: Uuid,
    pub database_id: Option<Uuid>,
    pub personal_project_id: Option<Uuid>,
    pub revision: u64,
    pub records: Vec<Record>,
    #[serde(default)]
    pub conflicts: Vec<Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub request: Value,
    pub captured: BTreeMap<String, Value>,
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
    if records.len() > MAX_RECORDS || serde_json::to_vec(&records).unwrap().len() > LIMIT {
        return Err(bad(
            "База превышает лимит синхронизации: 50 000 записей / 64 MiB",
        ));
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
    if let Some(raw) = tx
        .query_row(
            "SELECT json FROM sync_pending WHERE server=?1",
            [&sid],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(sql)?
    {
        return serde_json::from_str(&raw)
            .map_err(|_| bad("Повреждён сохранённый запрос синхронизации"));
    }
    let captured = export(&tx)?;
    let mut changes = vec![];
    let mut baselines = BTreeMap::new();
    let mut stmt = tx
        .prepare("SELECT kind,id,revision,value FROM sync_baselines WHERE server=?1")
        .map_err(sql)?;
    for row in stmt
        .query_map([&sid], |r| {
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
    drop(stmt);
    let keys: std::collections::BTreeSet<_> =
        captured.keys().chain(baselines.keys()).cloned().collect();
    for key in keys {
        let (kind, id) = key.split_once(':').unwrap();
        let conflicted: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3)",
                params![sid, kind, id],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if conflicted {
            continue;
        }
        let local = captured.get(&key).cloned().unwrap_or(Value::Null);
        let (revision, base) = baselines.get(&key).cloned().unwrap_or((0, Value::Null));
        if local != base {
            if revision == 0
                && remote
                    .records
                    .iter()
                    .any(|r| r.key() == key && r.value == local && !r.deleted)
            {
                continue;
            }
            changes.push(json!({"kind":kind,"id":id,"base_revision":revision,"value":local}));
        }
    }
    let pending = Pending {
        request: json!({"request_id":Uuid::new_v4(),"database_id":database_id,"personal_project_id":personal,"changes":changes}),
        captured,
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
            if !record.deleted
                && record.value["text"]
                    .as_str()
                    .is_none_or(|s| s.len() > 65536)
            {
                return Err(bad("Некорректный шаблон"));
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
fn apply_record(conn: &Connection, record: &Record) -> Result<()> {
    validate_record(record)?;
    match record.kind.as_str() {
        "project" if record.deleted => {
            conn.execute(
                "DELETE FROM sync_project_parents WHERE project_id=?1",
                [&record.id],
            )
            .map_err(sql)?;
            conn.execute(
                "DELETE FROM pending_imports WHERE project_id=?1",
                [&record.id],
            )
            .map_err(sql)?;
            conn.execute(
                "DELETE FROM instruction_files WHERE project_id=?1",
                [&record.id],
            )
            .map_err(sql)?;
            conn.execute("DELETE FROM projects WHERE id=?1", [&record.id])
                .map_err(sql)?;
        }
        "project" => {
            let p: Project = decode(record.value["project"].clone())?;
            conn.execute("INSERT INTO projects(id,json,path,connected_at) VALUES(?1,?2,'',?3) ON CONFLICT(id) DO UPDATE SET json=excluded.json",params![record.id,encode(&record.value["project"])?,p.created_at]).map_err(sql)?;
            conn.execute("INSERT INTO sync_project_parents(project_id,parent_id) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET parent_id=excluded.parent_id",params![record.id,record.value["parent_project_id"].as_str()]).map_err(sql)?;
        }
        "task" => {
            let (project, id) = record.id.split_once('/').unwrap();
            if record.deleted {
                conn.execute(
                    "DELETE FROM tasks WHERE project_id=?1 AND id=?2",
                    params![project, id],
                )
                .map_err(sql)?;
            } else {
                let raw = encode(&record.value)?;
                conn.execute("INSERT INTO tasks(project_id,id,json,etag) VALUES(?1,?2,?3,?4) ON CONFLICT(project_id,id) DO UPDATE SET json=excluded.json,etag=excluded.etag",params![project,id,raw,hash(raw.as_bytes())]).map_err(sql)?;
            }
        }
        "order" => {
            if record.deleted {
                conn.execute("DELETE FROM orders WHERE project_id=?1", [&record.id])
                    .map_err(sql)?;
            } else {
                conn.execute("INSERT INTO orders(project_id,ids) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET ids=excluded.ids",params![record.id,encode(&record.value["ids"])?]).map_err(sql)?;
            }
        }
        "template" => {
            if record.deleted {
                conn.execute(
                    "DELETE FROM instruction_templates WHERE scope=?1",
                    [&record.id],
                )
                .map_err(sql)?;
            } else {
                conn.execute("INSERT INTO instruction_templates(scope,text) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET text=excluded.text",params![record.id,record.value["text"].as_str().unwrap()]).map_err(sql)?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
fn base(conn: &Connection, sid: &str, record: &Record) -> Result<()> {
    conn.execute("INSERT INTO sync_baselines(server,kind,id,revision,value) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(server,kind,id) DO UPDATE SET revision=excluded.revision,value=excluded.value",params![sid,record.kind,record.id,record.revision as i64,serde_json::to_string(&record.value).unwrap()]).map_err(sql)?;
    Ok(())
}
fn archive(conn: &Connection, sid: &str, record: &Record, local: Value) -> Result<()> {
    let value = json!({"kind":record.kind,"id":record.id,"local":local,"remote":record,"detected_at":now()});
    let raw = serde_json::to_string(&value).unwrap();
    conn.execute(
        "INSERT INTO sync_conflict_history(id,json) VALUES(?1,?2)",
        params![Uuid::new_v4().to_string(), raw],
    )
    .map_err(sql)?;
    conn.execute("INSERT INTO sync_conflicts(server,kind,id,json) VALUES(?1,?2,?3,?4) ON CONFLICT(server,kind,id) DO UPDATE SET json=excluded.json",params![sid,record.kind,record.id,raw]).map_err(sql)?;
    Ok(())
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
    let current = export(&tx)?;
    let mut changed = 0;
    let mut actions = vec![];
    let mut merged = current.clone();
    let mut records = snapshot.records.clone();
    records.sort_by_key(|r| {
        let rank = match r.kind.as_str() {
            "project" => 0,
            "task" => 1,
            "order" => 2,
            _ => 3,
        };
        if r.deleted { 7 - rank } else { rank }
    });
    for record in &records {
        let key = record.key();
        let local = current.get(&key).cloned().unwrap_or(Value::Null);
        let captured = pending.captured.get(&key).cloned().unwrap_or(Value::Null);
        let remote_conflict = snapshot
            .conflicts
            .iter()
            .any(|c| c["kind"] == record.kind && c["id"] == record.id);
        let previous: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3)",
                params![sid, record.kind, record.id],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if (remote_conflict || previous || local != captured) && local != record.value {
            archive(&tx, &sid, record, local)?;
        } else {
            if local != record.value {
                actions.push(record.clone());
                if record.deleted {
                    merged.remove(&key);
                } else {
                    merged.insert(key, record.value.clone());
                }
            }
            tx.execute(
                "DELETE FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
                params![sid, record.kind, record.id],
            )
            .map_err(sql)?;
        }
        base(&tx, &sid, record)?;
    }
    if validate_graph(&merged, identity(&tx, "personal_project_id")?).is_err() {
        // A conflict may keep a local parent while a remote child/delete depends
        // on the other version. Acknowledge and archive the whole dependent
        // group instead of rolling back the very conflicts needed to resolve it.
        for record in &actions {
            archive(
                &tx,
                &sid,
                record,
                current.get(&record.key()).cloned().unwrap_or(Value::Null),
            )?;
        }
    } else {
        tx.execute_batch("SAVEPOINT sync_apply").map_err(sql)?;
        for record in &actions {
            apply_record(&tx, record)?;
        }
        if validate_graph(&export(&tx)?, identity(&tx, "personal_project_id")?).is_err() {
            tx.execute_batch("ROLLBACK TO sync_apply; RELEASE sync_apply")
                .map_err(sql)?;
            for record in &actions {
                archive(
                    &tx,
                    &sid,
                    record,
                    current.get(&record.key()).cloned().unwrap_or(Value::Null),
                )?;
            }
        } else {
            tx.execute_batch("RELEASE sync_apply").map_err(sql)?;
            changed = actions.len();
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
    tx.commit().map_err(sql)?;
    Ok(json!({"received":changed,"conflicts":count,"revision":snapshot.revision}))
}
pub fn conflicts(root: &Path, expected: &str, server: Uuid) -> Result<Vec<Value>> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    schema(&conn)?;
    let mut stmt = conn
        .prepare("SELECT json FROM sync_conflicts WHERE server=?1 ORDER BY kind,id")
        .map_err(sql)?;
    let current = export(&conn)?;
    stmt.query_map([server.to_string()], |r| r.get::<_, String>(0))
        .map_err(sql)?
        .map(|r| {
            let mut value: Value =
                serde_json::from_str(&r.map_err(sql)?).map_err(|_| bad("Повреждён конфликт"))?;
            let key = format!(
                "{}:{}",
                value["kind"].as_str().unwrap_or(""),
                value["id"].as_str().unwrap_or("")
            );
            value["local"] = current.get(&key).cloned().unwrap_or(Value::Null);
            Ok(value)
        })
        .collect()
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
    let raw: String = tx
        .query_row(
            "SELECT json FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
            params![sid, kind, id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let saved: Value = decode(serde_json::from_str(&raw).map_err(|_| bad("Повреждён конфликт"))?)?;
    let fresh = snapshot
        .records
        .iter()
        .find(|r| r.kind == kind && r.id == id)
        .ok_or_else(|| bad("Сервер не вернул конфликтную запись"))?;
    if saved["remote"] == serde_json::to_value(fresh).unwrap() {
        return Ok(false);
    }
    let local = export(&tx)?
        .get(&format!("{kind}:{id}"))
        .cloned()
        .unwrap_or(Value::Null);
    archive(&tx, &sid, fresh, local)?;
    base(&tx, &sid, fresh)?;
    tx.commit().map_err(sql)?;
    Ok(true)
}
pub fn resolve(
    root: &Path,
    expected: &str,
    server: Uuid,
    kind: &str,
    id: &str,
    expected_local: &str,
    choice: &str,
) -> Result<()> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (mut conn, _) = database::selected(root)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    schema(&tx)?;
    let raw: String = tx
        .query_row(
            "SELECT json FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
            params![server.to_string(), kind, id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let value: Value = serde_json::from_str(&raw).map_err(|_| bad("Повреждён конфликт"))?;
    let remote: Record = decode(value["remote"].clone())?;
    let local = export(&tx)?
        .get(&format!("{kind}:{id}"))
        .cloned()
        .unwrap_or(Value::Null);
    if hash(serde_json::to_string(&local).unwrap().as_bytes()) != expected_local {
        return Err(bad("Локальная запись изменилась. Обновите конфликт"));
    }
    match choice {
        "server" => apply_record(&tx, &remote)?,
        "local" => {}
        _ => return Err(bad("Выберите локальную или серверную версию")),
    }
    validate_graph(&export(&tx)?, identity(&tx, "personal_project_id")?)?;
    base(&tx, &server.to_string(), &remote)?;
    tx.execute(
        "DELETE FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
        params![server.to_string(), kind, id],
    )
    .map_err(sql)?;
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
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    struct Fixture {
        dir: TempDir,
        store: Store,
        context: String,
        server: Uuid,
        db: Uuid,
        personal: Uuid,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let store = Store::new(dir.path()).unwrap();
            let info = store.request("database.get", json!({})).unwrap();
            let projects = store.request("projects.list", json!({})).unwrap();
            Self {
                context: info["context"].as_str().unwrap().into(),
                db: serde_json::from_value(info["database_id"].clone()).unwrap(),
                personal: serde_json::from_value(projects["personal_project_id"].clone()).unwrap(),
                dir,
                store,
                server: Uuid::new_v4(),
            }
        }
        fn empty(&self) -> Snapshot {
            Snapshot {
                server_id: self.server,
                database_id: None,
                personal_project_id: None,
                revision: 0,
                records: vec![],
                conflicts: vec![],
            }
        }
        fn snapshot(&self) -> Snapshot {
            let (conn, _) = database::selected(self.dir.path()).unwrap();
            let rows = export(&conn).unwrap();
            Snapshot {
                server_id: self.server,
                database_id: Some(self.db),
                personal_project_id: Some(self.personal),
                revision: rows.len() as u64,
                records: rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, (key, value))| {
                        let (kind, id) = key.split_once(':').unwrap();
                        Record {
                            kind: kind.into(),
                            id: id.into(),
                            revision: i as u64 + 1,
                            value,
                            deleted: false,
                        }
                    })
                    .collect(),
                conflicts: vec![],
            }
        }
        fn baseline(&self) -> Snapshot {
            let pending = prepare(self.dir.path(), &self.context, &self.empty()).unwrap();
            let snapshot = self.snapshot();
            finish(self.dir.path(), &self.context, &pending, &snapshot).unwrap();
            snapshot
        }
        fn task(&self, project: Uuid, title: &str) -> TaskView {
            decode(
                self.store
                    .request(
                        "tasks.create",
                        json!({"project_id":project,"title":title,"request_id":Uuid::new_v4()}),
                    )
                    .unwrap(),
            )
            .unwrap()
        }
        fn update(&self, view: &TaskView, patch: Value) -> TaskView {
            decode(self.store.request("tasks.update",json!({"project_id":view.task.project_id,"task_id":view.task.id,"expected_etag":view.etag,"request_id":Uuid::new_v4(),"patch":patch})).unwrap()).unwrap()
        }
        fn project(&self) -> Uuid {
            let path = self.dir.path().join("project");
            fs::create_dir(&path).unwrap();
            let result = self
                .store
                .request(
                    "projects.connect",
                    json!({"path":path,"request_id":Uuid::new_v4()}),
                )
                .unwrap();
            serde_json::from_value(result["project_id"].clone()).unwrap()
        }
    }
    #[test]
    fn recurring_series_and_occurrence_survive_sync_restore() {
        let f = Fixture::new();
        let initial = f.baseline();
        let series: TaskView = decode(f.store.request("tasks.create", json!({
            "project_id":f.personal,"title":"Повтор","request_id":Uuid::new_v4(),
            "extensions":{"pts.recurrence":{"kind":"weekdays","weekdays":[1,5],"start_on":"2024-01-01","timezone":"UTC"}}
        })).unwrap()).unwrap();
        let updated = f.update(&series, json!({"status":"done","outcome":"Сделано"}));
        let pending = prepare(f.dir.path(), &f.context, &initial).unwrap();
        let changes = pending.request["changes"].as_array().unwrap();
        assert_eq!(
            changes
                .iter()
                .filter(|change| change["kind"] == "task")
                .count(),
            2
        );

        let snapshot = f.snapshot();
        let restored = f.dir.path().join("recurring-sync.sqlite3");
        restore_file(f.dir.path(), &f.context, &restored, &snapshot).unwrap();
        let conn = Connection::open(restored).unwrap();
        let records = export(&conn).unwrap();
        let original = &records[&format!("task:{}/{}", f.personal, updated.task.id)];
        assert_eq!(original["status"], "todo");
        assert_eq!(original["planned_on"], json!(updated.task.planned_on));
        let history = records
            .values()
            .find(|value| value["extensions"].get(RECURRENCE_OCCURRENCE_KEY).is_some())
            .unwrap();
        assert_eq!(
            history["extensions"][RECURRENCE_OCCURRENCE_KEY]["series_id"],
            json!(series.task.id)
        );
        assert_eq!(history["outcome"], "Сделано");
    }

    #[test]
    fn pending_replay_local_edit_and_conflict_resolution_are_durable() {
        let f = Fixture::new();
        let task = f.task(f.personal, "Initial");
        let mut remote = f.baseline();
        let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
        assert_eq!(
            pending.request,
            prepare(f.dir.path(), &f.context, &remote).unwrap().request
        );
        f.update(&task, json!({"title":"Local while HTTP"}));
        remote.revision += 1;
        let r = remote
            .records
            .iter_mut()
            .find(|r| r.kind == "task")
            .unwrap();
        r.value["title"] = json!("Remote title");
        r.revision = remote.revision;
        finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
        let rows = conflicts(f.dir.path(), &f.context, f.server).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["local"]["title"], "Local while HTTP");
        let local_hash = hash(serde_json::to_string(&rows[0]["local"]).unwrap().as_bytes());
        remote.revision += 1;
        let record = remote
            .records
            .iter_mut()
            .find(|r| r.kind == "task")
            .unwrap();
        record.revision = remote.revision;
        record.value["title"] = json!("Latest remote title");
        let id = format!("{}/{}", f.personal, task.task.id);
        assert!(refresh_conflict(f.dir.path(), &f.context, &remote, "task", &id).unwrap());
        assert!(!refresh_conflict(f.dir.path(), &f.context, &remote, "task", &id).unwrap());
        let archived = conflicts(f.dir.path(), &f.context, f.server).unwrap();
        assert_eq!(
            archived[0]["remote"]["value"]["title"],
            "Latest remote title"
        );
        resolve(
            f.dir.path(),
            &f.context,
            f.server,
            "task",
            &format!("{}/{}", f.personal, task.task.id),
            &local_hash,
            "server",
        )
        .unwrap();
        assert!(
            conflicts(f.dir.path(), &f.context, f.server)
                .unwrap()
                .is_empty()
        );
        let actual = f
            .store
            .request(
                "tasks.get",
                json!({"project_id":f.personal,"task_id":task.task.id}),
            )
            .unwrap();
        assert_eq!(actual["task"]["title"], "Latest remote title");
    }
    #[test]
    fn physical_deletion_removes_dependencies_before_project() {
        let f = Fixture::new();
        let project = f.project();
        f.task(project, "Delete");
        let mut remote = f.baseline();
        let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
        {
            let (conn, _) = database::selected(f.dir.path()).unwrap();
            conn.execute(
                "INSERT INTO pending_imports(project_id,reason) VALUES(?1,'test')",
                [project.to_string()],
            )
            .unwrap();
        }
        for r in &mut remote.records {
            if r.id == project.to_string() || r.id.starts_with(&format!("{project}/")) {
                remote.revision += 1;
                r.value = Value::Null;
                r.deleted = true;
                r.revision = remote.revision;
            }
        }
        finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
        let (conn, _) = database::selected(f.dir.path()).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM projects WHERE id=?1",
                [project.to_string()],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
    #[test]
    fn merged_parent_cycle_becomes_resolvable_conflicts_not_stuck_pending() {
        let f = Fixture::new();
        let a = f.task(f.personal, "A");
        let b = f.task(f.personal, "B");
        let mut remote = f.baseline();
        f.update(&a, json!({"parent_task_id":b.task.id}));
        let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
        remote.revision += 1;
        let r = remote
            .records
            .iter_mut()
            .find(|r| r.id == format!("{}/{}", f.personal, b.task.id))
            .unwrap();
        r.value["parent_task_id"] = json!(a.task.id);
        r.revision = remote.revision;
        remote
            .conflicts
            .push(json!({"kind":"task","id":format!("{}/{}",f.personal,a.task.id)}));
        finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
        let rows = conflicts(f.dir.path(), &f.context, f.server).unwrap();
        assert_eq!(rows.len(), 2);
        for id in [a.task.id, b.task.id] {
            let row = conflicts(f.dir.path(), &f.context, f.server)
                .unwrap()
                .into_iter()
                .find(|r| r["id"] == format!("{}/{}", f.personal, id))
                .unwrap();
            let h = hash(serde_json::to_string(&row["local"]).unwrap().as_bytes());
            resolve(
                f.dir.path(),
                &f.context,
                f.server,
                "task",
                &format!("{}/{}", f.personal, id),
                &h,
                "server",
            )
            .unwrap();
        }
        assert!(
            conflicts(f.dir.path(), &f.context, f.server)
                .unwrap()
                .is_empty()
        );
        let again = prepare(f.dir.path(), &f.context, &remote).unwrap();
        assert_ne!(again.request["request_id"], pending.request["request_id"]);
        assert!(again.request["changes"].as_array().unwrap().is_empty());
    }
    #[test]
    fn restore_preserves_json_and_never_overwrites_existing_file() {
        let f = Fixture::new();
        let project = f.project();
        f.task(project, "Restored");
        let mut snapshot = f.baseline();
        let task = snapshot
            .records
            .iter_mut()
            .find(|r| r.kind == "task")
            .unwrap();
        task.value["extensions"]["test.portable"] = json!("Preserved optional field");
        let target = f.dir.path().join("restored.sqlite3");
        restore_file(f.dir.path(), &f.context, &target, &snapshot).unwrap();
        assert!(restore_file(f.dir.path(), &f.context, &target, &snapshot).is_err());
        let conn = Connection::open(&target).unwrap();
        assert_eq!(identity(&conn, "database_id").unwrap(), f.db);
        assert_eq!(
            conn.query_row(
                "SELECT path FROM projects WHERE id=?1",
                [project.to_string()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            ""
        );
        assert!(
            export(&conn)
                .unwrap()
                .values()
                .any(|v| v["title"] == "Restored"
                    && v["extensions"]["test.portable"] == "Preserved optional field")
        );
    }
    #[test]
    fn portable_idea_flags_preserve_categories_and_reject_invalid_combinations() {
        let f = Fixture::new();
        let task = f.task(f.personal, "Portable idea");
        let mut value = serde_json::to_value(task.task).unwrap();
        value["extensions"] = json!({"pts.idea":true,"custom":"preserved"});
        portable_task(&value).unwrap();
        assert_eq!(value["extensions"]["custom"], "preserved");
        value["extensions"]["ltt.inactive"] = json!(true);
        assert!(portable_task(&value).is_err());
        value["extensions"]["pts.inactive"] = json!(false);
        portable_task(&value).unwrap();
        value["extensions"]["pts.idea"] = json!("true");
        assert!(portable_task(&value).is_err());
    }
    #[test]
    fn portable_validation_preserves_optional_outcome_without_requiring_newer_domain() {
        let f = Fixture::new();
        let task = f.task(f.personal, "Portable");
        let mut value = serde_json::to_value(task.task).unwrap();
        value["outcome"] = json!("Preserved optional field");
        portable_task(&value).unwrap();
        assert_eq!(value["outcome"], "Preserved optional field");
        value["outcome"] = json!(42);
        assert!(portable_task(&value).is_err());
    }
    #[test]
    fn malformed_snapshot_cycle_and_missing_personal_are_rejected() {
        let f = Fixture::new();
        let a = f.task(f.personal, "A");
        let b = f.task(f.personal, "B");
        let mut s = f.snapshot();
        for r in &mut s.records {
            if r.id == format!("{}/{}", f.personal, a.task.id) {
                r.value["parent_task_id"] = json!(b.task.id);
            }
            if r.id == format!("{}/{}", f.personal, b.task.id) {
                r.value["parent_task_id"] = json!(a.task.id);
            }
        }
        assert!(validate_snapshot(&s).is_err());
        let mut s = f.snapshot();
        s.records.retain(|r| r.kind != "project");
        assert!(validate_snapshot(&s).is_err());
    }
}
