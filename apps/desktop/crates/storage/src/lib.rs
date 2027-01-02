//! Portable SQLite is authoritative. Project folders contain identity markers only.
mod agent_instructions;
mod database;
#[cfg(test)]
#[path = "../../../../../tests/rust/storage/unit/legacy/mod.rs"]
mod legacy;
#[cfg(test)]
#[path = "../../../../../tests/rust/storage/unit/project_location_tests.rs"]
mod project_location_tests;
mod project_locations;
mod queries;
mod recurrence;
#[cfg(test)]
#[path = "../../../../../tests/rust/storage/unit/sqlite_tests.rs"]
mod sqlite_tests;
pub mod sync;

pub use database::{active_database_id, database_info};
use pts_domain::*;
use queries::compare_tasks;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn io(error: std::io::Error) -> ApiError {
    database::io(error)
}
fn sql(error: rusqlite::Error) -> ApiError {
    database::sql(error)
}
fn encode<T: Serialize>(value: &T) -> Result<String> {
    let text = serde_json::to_string(value).map_err(|e| ApiError::field("json", &e.to_string()))?;
    if text.len() > 262144 {
        return Err(ApiError::field("task", "Данные превышают 256 KiB"));
    }
    Ok(text)
}
fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    decode(strict_json(text.as_bytes())?)
}

pub struct Store {
    root: PathBuf,
    caller: String,
}
impl Store {
    pub fn new(root: &Path) -> Result<Self> {
        database::directory(root)?;
        Ok(Self {
            root: root.canonicalize().map_err(io)?,
            caller: "owner".into(),
        })
    }
    pub fn for_caller(mut self, caller: &str) -> Self {
        self.caller = caller.into();
        self
    }
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        let request_id = params
            .get("request_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let result = (|| {
            let _guard = database::installation_lock(&self.root)?;
            if method.starts_with("database.") {
                if self.caller != "owner" {
                    return Err(ApiError::new(
                        ErrorCode::AccessDenied,
                        "Управление базой доступно только владельцу",
                    ));
                }
                return database::request(&self.root, method, params);
            }
            if method.starts_with("instructions.") && self.caller != "owner" {
                return Err(ApiError::new(
                    ErrorCode::AccessDenied,
                    "Настройки и запись AGENTS.md доступны только владельцу",
                ));
            }
            if method == "tasks.move" && self.caller != "owner" {
                return Err(ApiError::new(
                    ErrorCode::AccessDenied,
                    "Перенос доступен только владельцу",
                ));
            }
            let (mut connection, _) = database::selected(&self.root)?;
            let mutation = is_mutation(method);
            if mutation && connection.is_readonly("main").map_err(sql)? {
                return Err(ApiError::new(
                    ErrorCode::ReadOnly,
                    "База доступна только для чтения",
                ));
            }
            let behavior = if mutation {
                rusqlite::TransactionBehavior::Immediate
            } else {
                rusqlite::TransactionBehavior::Deferred
            };
            let transaction = connection
                .transaction_with_behavior(behavior)
                .map_err(sql)?;
            let store = SqlStore { conn: &transaction };
            if matches!(
                method,
                "projects.list" | "projects.get" | "projects.connect"
            ) {
                store.refresh_project_locations()?;
            }
            let mut receipt_key = None;
            if mutation {
                if method.starts_with("tasks.") {
                    let key = if method == "tasks.copy" {
                        "target_project_id"
                    } else {
                        "project_id"
                    };
                    let project: Uuid = decode(params[key].clone())?;
                    store.writable_project(project)?;
                }
                let id = params
                    .get("request_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ApiError::field("request_id", "Требуется UUID"))?;
                Uuid::parse_str(id).map_err(|_| ApiError::field("request_id", "Требуется UUID"))?;
                let normalized = normalized_payload(method, &params)?;
                let payload = serde_json::to_string(&normalized).unwrap();
                let old: Option<(String, String)> = transaction.query_row("SELECT payload,result FROM receipts WHERE caller=?1 AND method=?2 AND request_id=?3", params![self.caller,method,id], |row| Ok((row.get(0)?,row.get(1)?))).optional().map_err(sql)?;
                if let Some((old_payload, result)) = old {
                    if compatible_receipt_payload(method, parse::<Value>(&old_payload)?)
                        != normalized
                    {
                        return Err(ApiError::new(
                            ErrorCode::IdempotencyMismatch,
                            "request_id уже использован с другими данными",
                        ));
                    }
                    return receipt_result(&result);
                }
                let legacy_key = hash(format!("{}:{method}:{id}", self.caller).as_bytes());
                let legacy: Option<(String, String)> = transaction
                    .query_row(
                        "SELECT payload,result FROM legacy_receipts WHERE key=?1",
                        [legacy_key],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(sql)?;
                if let Some((old_payload, result)) = legacy {
                    if compatible_receipt_payload(method, parse::<Value>(&old_payload)?)
                        != normalized
                    {
                        return Err(ApiError::new(
                            ErrorCode::IdempotencyMismatch,
                            "request_id уже использован с другими данными",
                        ));
                    }
                    return receipt_result(&result);
                }
                receipt_key = Some((id.to_owned(), payload));
            }
            let value = match method {
                "projects.list" => {
                    let _: Empty = decode(params)?;
                    store.projects()
                }
                "projects.get" => {
                    let input: ProjectId = decode(params)?;
                    Ok(json!(store.project(input.project_id)?))
                }
                "projects.connect" => store.connect(decode(params)?),
                "tasks.get" => {
                    let input: GetTask = decode(params)?;
                    Ok(json!(store.task(input.project_id, input.task_id)?))
                }
                "tasks.list" => store.list(decode(params)?),
                "tasks.create" => store.create(decode(params)?),
                "tasks.update" => store.update(decode(params)?),
                "tasks.delete" => store.mutate(decode(params)?, true),
                "tasks.restore" => store.mutate(decode(params)?, false),
                "tasks.copy" => store.copy_task(decode(params)?),
                "tasks.move" => sync::moves::local(&store, decode(params)?),
                "tasks.reorder" => store.reorder(decode(params)?),
                "dashboard.get" => store.dashboard(decode(params)?),
                name if name.starts_with("instructions.") => {
                    agent_instructions::request(&transaction, name, params)
                }
                _ => Err(ApiError::new(
                    ErrorCode::ValidationError,
                    "Неизвестный метод",
                )),
            }?;
            if let Some((id, payload)) = receipt_key {
                transaction.execute("INSERT INTO receipts(caller,method,request_id,payload,result) VALUES(?1,?2,?3,?4,?5)",params![self.caller,method,id,payload,serde_json::to_string(&value).unwrap()]).map_err(sql)?;
            }
            transaction.commit().map_err(sql)?;
            Ok(value)
        })();
        result.map_err(|mut error| {
            error.request_id = request_id;
            error
        })
    }
}
fn is_mutation(method: &str) -> bool {
    matches!(
        method,
        "projects.connect"
            | "tasks.create"
            | "tasks.update"
            | "tasks.delete"
            | "tasks.restore"
            | "tasks.copy"
            | "tasks.move"
            | "tasks.reorder"
            | "instructions.update"
            | "instructions.apply"
            | "instructions.v2.save"
            | "instructions.v2.publish"
    )
}
// Preserve request replay across additive DTO fields without rewriting receipts.
fn compatible_receipt_payload(method: &str, mut value: Value) -> Value {
    if method == "tasks.create"
        && let Some(object) = value.as_object_mut()
    {
        object.entry("outcome").or_insert(json!(""));
    } else if method == "tasks.update"
        && let Some(patch) = value.get_mut("patch").and_then(Value::as_object_mut)
    {
        patch.entry("outcome").or_insert(Value::Null);
    }
    value
}
fn receipt_result(raw: &str) -> Result<Value> {
    let mut value: Value = parse(raw)?;
    if let Some(task) = value.get_mut("task").and_then(Value::as_object_mut) {
        task.entry("outcome").or_insert(json!(""));
    }
    Ok(value)
}
fn normalized_payload(method: &str, value: &Value) -> Result<Value> {
    Ok(match method {
        "tasks.create" => {
            let mut p: CreateTask = decode(value.clone())?;
            p.title = p.title.trim().into();
            p.tags = p.tags.into_iter().map(|t| t.trim().into()).collect();
            json!(p)
        }
        "tasks.update" => {
            json!(decode::<UpdateTask>(value.clone())?)
        }
        "tasks.delete" | "tasks.restore" => json!(decode::<MutateTask>(value.clone())?),
        "tasks.copy" => json!(decode::<CopyTask>(value.clone())?),
        "tasks.move" => json!(decode::<MoveTask>(value.clone())?),
        "tasks.reorder" => json!(decode::<ReorderTask>(value.clone())?),
        "projects.connect" => {
            let mut p: ConnectProject = decode(value.clone())?;
            p.path = Path::new(&p.path)
                .canonicalize()
                .map_err(io)?
                .to_string_lossy()
                .into();
            json!(p)
        }
        _ => value.clone(),
    })
}

struct SqlStore<'a> {
    conn: &'a Connection,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    schema_version: u32,
    project_id: Uuid,
}
impl SqlStore<'_> {
    fn personal(&self) -> Result<Uuid> {
        let id: String = self
            .conn
            .query_row(
                "SELECT value FROM metadata WHERE key='personal_project_id'",
                [],
                |r| r.get(0),
            )
            .map_err(sql)?;
        Uuid::parse_str(&id).map_err(|_| {
            ApiError::new(
                ErrorCode::RecoveryRequired,
                "Некорректный ID личного проекта",
            )
        })
    }
    fn project(&self, id: Uuid) -> Result<ProjectView> {
        let (raw, path): (String, String) = self
            .conn
            .query_row(
                "SELECT json,path FROM projects WHERE id=?1",
                [id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sql)?
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "Проект не найден в базе"))?;
        let project: Project = parse(&raw)?;
        project.validate()?;
        if project.id != id {
            return Err(ApiError::new(
                ErrorCode::RecoveryRequired,
                "ID проекта не совпадает с записью базы",
            ));
        }
        let mut diagnostics = vec![];
        if id != self.personal()? && database::directory(Path::new(&path)).is_err() {
            diagnostics.push(Diagnostic { path:path.clone(),code:ErrorCode::ProjectUnavailable,message:"Папка проекта недоступна. Задачи сохранены в базе; подключите новое расположение папки.".into() });
        } else if id != self.personal()?
            && !database::project_marker(Path::new(&path))
                .ok()
                .flatten()
                .is_some_and(|marker| marker.project_id == id)
        {
            diagnostics.push(Diagnostic { path:path.clone(),code:ErrorCode::ProjectUnavailable,message:"Маркер папки отсутствует или относится к другому проекту. Подключите актуальную папку; задачи сохранены в базе.".into() });
        }
        let pending = self
            .conn
            .query_row(
                "SELECT reason FROM pending_imports WHERE project_id=?1",
                [id.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(sql)?;
        let availability = if pending.is_some() || self.conn.is_readonly("main").map_err(sql)? {
            Availability::ReadOnly
        } else {
            Availability::Available
        };
        if let Some(reason) = pending {
            diagnostics.push(Diagnostic {
                path: path.clone(),
                code: ErrorCode::RecoveryRequired,
                message: reason,
            });
        }
        Ok(ProjectView {
            project_id: id,
            name: project_locations::folder_name(&path).unwrap_or_else(|| project.name.clone()),
            project: Some(project),
            canonical_path: path,
            parent_project_id: sync::project_parent(self.conn, id)?,
            etag: Some(hash(raw.as_bytes())),
            availability,
            diagnostics,
        })
    }
    fn project_ids(&self) -> Result<Vec<Uuid>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM projects ORDER BY id")
            .map_err(sql)?;
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map_err(sql)?
            .map(|r| {
                let id = r.map_err(sql)?;
                Uuid::parse_str(&id).map_err(|_| {
                    ApiError::new(ErrorCode::RecoveryRequired, "Некорректный ID проекта")
                })
            })
            .collect()
    }
    fn projects(&self) -> Result<Value> {
        Ok(json!(ProjectsList {
            personal_project_id: Some(self.personal()?),
            projects: self
                .project_ids()?
                .into_iter()
                .map(|id| self.project(id))
                .collect::<Result<Vec<_>>>()?
        }))
    }
    fn writable_project(&self, id: Uuid) -> Result<ProjectView> {
        let view = self.project(id)?;
        if !matches!(view.availability, Availability::Available)
            || view
                .project
                .as_ref()
                .is_some_and(|p| p.archived_at.is_some())
        {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "Проект архивирован или ожидает импорта старых данных",
            ));
        }
        Ok(view)
    }
    fn connect(&self, input: ConnectProject) -> Result<Value> {
        let requested = Path::new(&input.path);
        if !requested.is_absolute() {
            return Err(ApiError::field("path", "Требуется абсолютный путь"));
        }
        database::directory(requested)?;
        let root = requested.canonicalize().map_err(io)?;
        let path = root
            .to_str()
            .ok_or_else(|| ApiError::field("path", "Путь должен быть UTF-8"))?;
        let marker = database::project_marker(&root)?;
        let legacy_path = root.join(".tasks/project.json");
        let legacy = if marker.is_none() && legacy_path.exists() {
            let p: Project = parse(&database::read_text(&legacy_path, 262144)?)?;
            p.validate()?;
            Some(p)
        } else {
            None
        };
        let identity = marker
            .as_ref()
            .map(|m| m.project_id)
            .or_else(|| legacy.as_ref().map(|p| p.id));
        let existing_path: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE path=?1 AND id != ?2",
                params![path, self.personal()?.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?;
        let id = identity
            .or_else(|| existing_path.as_ref().and_then(|v| Uuid::parse_str(v).ok()))
            .unwrap_or_else(Uuid::new_v4);
        if id == self.personal()? {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Личный проект не привязывается к внешней папке",
            ));
        }
        if existing_path
            .as_ref()
            .is_some_and(|known| known != &id.to_string())
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Путь уже связан с другим проектом",
            ));
        }
        let known: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM projects WHERE id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?;
        if let Some(known) = known {
            if known != path && !database::definitely_missing(Path::new(&known))? {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Копия ID проекта: прежняя папка существует или её отсутствие нельзя подтвердить",
                ));
            }
            let pending: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pending_imports WHERE project_id=?1)",
                    [id.to_string()],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if pending {
                let old: Project = parse(&database::read_text(
                    &root.join(".tasks/project.json"),
                    262144,
                )?)?;
                if old.id != id {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "Старый проект не совпадает с маркером",
                    ));
                }
                let existing: i64 = self
                    .conn
                    .query_row(
                        "SELECT count(*) FROM tasks WHERE project_id=?1",
                        [id.to_string()],
                        |r| r.get(0),
                    )
                    .map_err(sql)?;
                if existing != 0 {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "Нельзя импортировать старые задачи поверх новых",
                    ));
                }
                self.conn
                    .execute(
                        "DELETE FROM pending_imports WHERE project_id=?1",
                        [id.to_string()],
                    )
                    .map_err(sql)?;
                let connected: String = self
                    .conn
                    .query_row(
                        "SELECT connected_at FROM projects WHERE id=?1",
                        [id.to_string()],
                        |r| r.get(0),
                    )
                    .map_err(sql)?;
                self.conn
                    .execute("DELETE FROM projects WHERE id=?1", [id.to_string()])
                    .map_err(sql)?;
                database::import_project(self.conn, &root, &old, path, &connected)?;
            }
            database::ensure_marker(&root, id)?;
            self.conn
                .execute(
                    "UPDATE projects SET path=?2 WHERE id=?1",
                    params![id.to_string(), path],
                )
                .map_err(sql)?;
        } else {
            let name = {
                root.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into()
            };
            let mut project = legacy.clone().unwrap_or_else(|| Project::new(name));
            project.name = project_locations::folder_name(path).unwrap_or(project.name);
            project.id = id;
            project.validate()?;
            if legacy.is_some() {
                database::import_project(self.conn, &root, &project, path, &now())?;
            } else {
                self.conn
                    .execute(
                        "INSERT INTO projects(id,json,path,connected_at) VALUES(?1,?2,?3,?4)",
                        params![id.to_string(), encode(&project)?, path, now()],
                    )
                    .map_err(sql)?;
            }
            database::ensure_marker(&root, id)?;
        }
        self.refresh_project_locations()?;
        Ok(json!(self.project(id)?))
    }
    fn task(&self, project: Uuid, id: Uuid) -> Result<TaskView> {
        self.project(project)?;
        let raw: String = self
            .conn
            .query_row(
                "SELECT json FROM tasks WHERE project_id=?1 AND id=?2",
                params![project.to_string(), id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "Задача не найдена"))?;
        let etag = hash(raw.as_bytes());
        let task: Task = parse(&raw)?;
        task.validate()?;
        if task.id != id || task.project_id != project {
            return Err(ApiError::new(
                ErrorCode::RecoveryRequired,
                "Неверная связь задачи в базе",
            ));
        }
        let availability = if self.conn.is_readonly("main").map_err(sql)? {
            Availability::ReadOnly
        } else {
            Availability::Available
        };
        Ok(TaskView {
            task,
            etag,
            availability,
            committed: false,
            index_pending: false,
        })
    }
    fn all_tasks(&self, project: Uuid) -> Result<Vec<TaskView>> {
        self.project(project)?;
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM tasks WHERE project_id=?1 ORDER BY id")
            .map_err(sql)?;
        let ids = stmt
            .query_map([project.to_string()], |r| r.get::<_, String>(0))
            .map_err(sql)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(sql)?;
        ids.into_iter()
            .map(|id| {
                self.task(
                    project,
                    Uuid::parse_str(&id).map_err(|_| {
                        ApiError::new(ErrorCode::RecoveryRequired, "Некорректный ID задачи")
                    })?,
                )
            })
            .collect()
    }
    fn save_task(&self, task: Task) -> Result<Value> {
        task.validate()?;
        let raw = encode(&task)?;
        let etag = hash(raw.as_bytes());
        self.conn.execute("INSERT INTO tasks(project_id,id,json,etag) VALUES(?1,?2,?3,?4) ON CONFLICT(project_id,id) DO UPDATE SET json=excluded.json,etag=excluded.etag",params![task.project_id.to_string(),task.id.to_string(),raw,etag]).map_err(sql)?;
        Ok(json!(TaskView {
            task,
            etag,
            availability: Availability::Available,
            committed: true,
            index_pending: false
        }))
    }
    fn expected(&self, project: Uuid, id: Uuid, etag: &str) -> Result<TaskView> {
        let view = self.task(project, id)?;
        if view.etag != etag {
            let mut e = ApiError::new(
                ErrorCode::Conflict,
                "Задача изменилась. Обновите актуальную версию",
            );
            e.current = Some(json!(view));
            return Err(e);
        }
        Ok(view)
    }
    fn validate_parent(&self, task: &Task) -> Result<()> {
        let mut seen = HashSet::from([task.id]);
        let mut next = task.parent_task_id;
        while let Some(id) = next {
            if !seen.insert(id) {
                return Err(ApiError::field("parent_task_id", "Родитель образует цикл"));
            }
            let parent = self.task(task.project_id, id).map_err(|_| {
                ApiError::field("parent_task_id", "Родитель не найден в этом проекте")
            })?;
            if parent
                .task
                .extensions
                .contains_key(RECURRENCE_OCCURRENCE_KEY)
            {
                return Err(ApiError::field(
                    "parent_task_id",
                    "Запись повтора не может быть родителем",
                ));
            }
            if parent.task.deleted_at.is_some() {
                return Err(ApiError::field(
                    "parent_task_id",
                    "Родитель находится в корзине",
                ));
            }
            next = parent.task.parent_task_id;
        }
        Ok(())
    }
    fn validate_links(&self, task: &Task) -> Result<()> {
        let root = PathBuf::from(self.project(task.project_id)?.canonical_path);
        if !task.file_links.is_empty() && !root.is_absolute() {
            return Err(ApiError::field(
                "file_links",
                "У проекта нет локальной папки для файловых ссылок",
            ));
        }
        for link in &task.file_links {
            let resolved = root.join(&link.path).canonicalize().map_err(io)?;
            if !resolved.starts_with(&root) {
                return Err(ApiError::field(
                    "file_links",
                    "Ссылка выходит за папку проекта",
                ));
            }
        }
        Ok(())
    }
    fn create(&self, input: CreateTask) -> Result<Value> {
        self.writable_project(input.project_id)?;
        if self.project_at_task_limit(input.project_id)? {
            return Err(ApiError::field("tasks", "Лимит проекта: 20000 задач"));
        }
        let task = Task::from_create(input, Uuid::new_v4())?;
        self.validate_parent(&task)?;
        self.validate_links(&task)?;
        self.save_task(task)
    }
    fn update(&self, input: UpdateTask) -> Result<Value> {
        self.writable_project(input.project_id)?;
        let mut task = self
            .expected(input.project_id, input.task_id, &input.expected_etag)?
            .task;
        if task.deleted_at.is_some() {
            return Err(ApiError::new(ErrorCode::ReadOnly, "Задача в корзине"));
        }
        let parent = input.patch.parent_task_id.is_some();
        let links = input.patch.file_links.is_some();
        let occurrence = self.apply_task_patch(&mut task, input.patch, chrono::Utc::now())?;
        if parent {
            self.validate_parent(&task)?;
        }
        if links {
            self.validate_links(&task)?;
        }
        if let Some(occurrence) = occurrence {
            self.save_task(occurrence)?;
        }
        self.save_task(task)
    }
    fn mutate(&self, input: MutateTask, deleted: bool) -> Result<Value> {
        self.writable_project(input.project_id)?;
        let mut task = self
            .expected(input.project_id, input.task_id, &input.expected_etag)?
            .task;
        if task.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY) {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "Запись повтора доступна только для чтения",
            ));
        }
        task.deleted_at = deleted.then(now);
        task.updated_at = now();
        task.revision = task
            .revision
            .checked_add(1)
            .ok_or_else(|| ApiError::field("revision", "Исчерпан счётчик"))?;
        self.save_task(task)
    }
    fn copy_task(&self, input: CopyTask) -> Result<Value> {
        self.writable_project(input.target_project_id)?;
        if self.project_at_task_limit(input.target_project_id)? {
            return Err(ApiError::field("tasks", "Лимит проекта: 20000 задач"));
        }
        let mut task = self
            .expected(input.project_id, input.task_id, &input.expected_etag)?
            .task;
        if input.project_id != input.target_project_id {
            task.file_links.clear();
        }
        task.extensions.remove(RECURRENCE_OCCURRENCE_KEY);
        task.id = Uuid::new_v4();
        task.project_id = input.target_project_id;
        task.parent_task_id = None;
        task.source = None;
        task.deleted_at = None;
        task.completed_at = None;
        task.status = TaskStatus::Todo;
        task.outcome.clear();
        task.updated_at = now();
        task.created_at = Some(task.updated_at.clone());
        task.revision = 1;
        for item in &mut task.checklist {
            item.id = Uuid::new_v4();
            item.done = false;
        }
        task.validate_recurrence_completion_size()?;
        self.save_task(task)
    }
    fn project_at_task_limit(&self, project: Uuid) -> Result<bool> {
        self.conn.query_row(
            r#"SELECT COUNT(*) >= 20000 FROM tasks
               WHERE project_id=?1 AND json_type(json,'$.extensions."pts.recurrence_occurrence"') IS NULL"#,
            [project.to_string()],
            |row| row.get(0),
        ).map_err(sql)
    }
    fn order(&self, project: Uuid) -> Result<Option<Vec<Uuid>>> {
        self.conn
            .query_row(
                "SELECT ids FROM orders WHERE project_id=?1",
                [project.to_string()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(sql)?
            .map(|v| parse(&v))
            .transpose()
    }
    fn order_etag(&self, project: Uuid, tasks: &[TaskView]) -> Result<String> {
        let mut versions = tasks
            .iter()
            .filter(|v| !v.task.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY))
            .map(|v| (v.task.id, &v.etag))
            .collect::<Vec<_>>();
        versions.sort_by_key(|v| v.0);
        Ok(hash(
            serde_json::to_string(&(self.order(project)?, versions))
                .unwrap()
                .as_bytes(),
        ))
    }
    fn merged_order(&self, project: Uuid, tasks: &[TaskView]) -> Result<Vec<Uuid>> {
        let order = self.order(project)?;
        let mut ids = order.clone().unwrap_or_default();
        let known = ids.iter().copied().collect::<HashSet<_>>();
        let mut remaining = tasks
            .iter()
            .filter(|v| {
                !known.contains(&v.task.id)
                    && !v.task.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY)
            })
            .collect::<Vec<_>>();
        if order.is_some() {
            remaining.sort_by(|a, b| {
                a.task
                    .created_at
                    .cmp(&b.task.created_at)
                    .then(a.task.id.cmp(&b.task.id))
            });
        } else {
            remaining.sort_by(|a, b| compare_tasks(a, b));
        }
        ids.extend(remaining.into_iter().map(|v| v.task.id));
        Ok(ids)
    }
    fn order_project_list(
        &self,
        project: Uuid,
        tasks: &mut [TaskView],
        _: &mut Vec<Diagnostic>,
    ) -> Result<Option<String>> {
        let etag = self.order_etag(project, tasks)?;
        if self.order(project)?.is_some() {
            let ranks = self
                .merged_order(project, tasks)?
                .into_iter()
                .enumerate()
                .map(|(i, id)| (id, i))
                .collect::<HashMap<_, _>>();
            tasks.sort_by(|a, b| {
                completed(&a.task).cmp(&completed(&b.task)).then_with(|| {
                    ranks
                        .get(&a.task.id)
                        .copied()
                        .unwrap_or(usize::MAX)
                        .cmp(&ranks.get(&b.task.id).copied().unwrap_or(usize::MAX))
                })
            });
        }
        Ok(Some(etag))
    }
    fn reorder(&self, input: ReorderTask) -> Result<Value> {
        self.writable_project(input.project_id)?;
        let tasks = self.all_tasks(input.project_id)?;
        if self.order_etag(input.project_id, &tasks)? != input.expected_order_etag {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Порядок или задачи изменились",
            ));
        }
        let source = tasks
            .iter()
            .find(|v| v.task.id == input.task_id)
            .ok_or_else(|| ApiError::field("task_id", "Задача не найдена"))?;
        let target = tasks
            .iter()
            .find(|v| v.task.id == input.target_task_id)
            .ok_or_else(|| ApiError::field("target_task_id", "Цель не найдена"))?;
        if source.task.id == target.task.id
            || source
                .task
                .extensions
                .contains_key(RECURRENCE_OCCURRENCE_KEY)
            || target
                .task
                .extensions
                .contains_key(RECURRENCE_OCCURRENCE_KEY)
            || source.task.deleted_at.is_some()
            || target.task.deleted_at.is_some()
            || completed(&source.task) != completed(&target.task)
        {
            return Err(ApiError::field(
                "target_task_id",
                "Перемещение допустимо между разными задачами одной группы",
            ));
        }
        let mut ids = self.merged_order(input.project_id, &tasks)?;
        ids.retain(|id| *id != input.task_id);
        let index = ids
            .iter()
            .position(|id| *id == input.target_task_id)
            .unwrap();
        ids.insert(
            index + usize::from(input.placement == TaskPlacement::After),
            input.task_id,
        );
        self.conn.execute("INSERT INTO orders(project_id,ids) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET ids=excluded.ids",params![input.project_id.to_string(),serde_json::to_string(&ids).unwrap()]).map_err(sql)?;
        Ok(json!(TaskOrderResult {
            project_id: input.project_id,
            order_etag: self.order_etag(input.project_id, &tasks)?
        }))
    }
}
fn completed(task: &Task) -> bool {
    matches!(task.status, TaskStatus::Done | TaskStatus::Canceled)
}
