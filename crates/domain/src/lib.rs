//! Portable P02 models. All filesystem and wire contracts originate here.
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashSet};
use unicode_casefold::UnicodeCaseFold;
use uuid::Uuid;

pub mod instruction_modules;
mod recurrence;
pub mod task_move;
pub use recurrence::{RECURRENCE_KEY, RECURRENCE_OCCURRENCE_KEY, Recurrence, RecurrenceOccurrence};

const TASK_EXTENSIONS_LIMIT: usize = 16 * 1024;
const TASK_JSON_LIMIT: usize = 256 * 1024;

/// Read a PTS task flag with legacy LTT fallback. An explicit PTS value wins.
pub fn task_extension_flag(extensions: &Map<String, Value>, name: &str) -> Option<bool> {
    extensions
        .get(&format!("pts.{name}"))
        .or_else(|| extensions.get(&format!("ltt.{name}")))
        .and_then(Value::as_bool)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    ValidationError,
    NotFound,
    AccessDenied,
    ProjectUnavailable,
    StorageUnavailable,
    ReadOnly,
    Conflict,
    IdempotencyMismatch,
    UnsupportedSchema,
    Busy,
    DiskFull,
    IoError,
    RecoveryRequired,
    CursorExpired,
    IntegrationUnavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub field_errors: BTreeMap<String, String>,
    pub retryable: bool,
    pub request_id: Option<String>,
    pub current: Option<Value>,
}
impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let retryable = matches!(
            code,
            ErrorCode::Busy | ErrorCode::IoError | ErrorCode::StorageUnavailable
        );
        Self {
            code,
            message: message.into(),
            field_errors: BTreeMap::new(),
            retryable,
            request_id: None,
            current: None,
        }
    }
    pub fn field(field: &str, message: &str) -> Self {
        let mut e = Self::new(ErrorCode::ValidationError, message);
        e.field_errors.insert(field.into(), message.into());
        e
    }
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for ApiError {}
fn require_fields(schema: &mut schemars::Schema) {
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        let names = props.keys().cloned().map(Value::String).collect();
        schema.insert("required".into(), Value::Array(names));
    }
}
fn project_view_fields(schema: &mut schemars::Schema) {
    require_fields(schema);
    if let Some(Value::Array(required)) = schema.get_mut("required") {
        required.retain(|name| name.as_str() != Some("parent_project_id"));
    }
}

pub type Result<T> = std::result::Result<T, ApiError>;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct DatabaseInfo {
    pub database_id: Uuid,
    pub path: String,
    pub schema_version: u32,
    pub context: String,
    pub available: bool,
    pub message: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatabasePathRequest {
    pub request_id: Uuid,
    pub path: String,
    pub expected_database: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstructionsQuery {
    pub project_id: Option<Uuid>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct InstructionsSettings {
    pub project_id: Option<Uuid>,
    pub text: Option<String>,
    pub effective_text: String,
    pub inherited: bool,
    pub etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateInstructions {
    pub project_id: Option<Uuid>,
    pub request_id: Uuid,
    pub text: Option<String>,
    pub expected_etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstructionsFileState {
    Missing,
    Current,
    Outdated,
    Conflict,
    Unavailable,
    ReadOnly,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct InstructionsStatus {
    pub project_id: Uuid,
    pub path: String,
    pub status: InstructionsFileState,
    pub file_etag: Option<String>,
    pub template_etag: String,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyInstructions {
    pub project_id: Uuid,
    pub request_id: Uuid,
    pub expected_file_etag: Option<String>,
    pub expected_template_etag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct Project {
    pub schema_version: u32,
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryEntry {
    pub project_id: Uuid,
    pub canonical_path: String,
    pub connected_at: String,
    pub last_known_name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct Registry {
    pub schema_version: u32,
    pub revision: u64,
    pub personal_project_id: Uuid,
    pub projects: Vec<RegistryEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct StorageManifest {
    pub schema_version: u32,
    pub storage_id: Uuid,
    pub created_at: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Todo,
    Doing,
    Waiting,
    Done,
    Canceled,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    #[default]
    None,
    Low,
    Medium,
    High,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Due {
    Date { date: String },
    Datetime { at: String, timezone: String },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChecklistItem {
    pub id: Uuid,
    pub text: String,
    pub done: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileLink {
    pub path: String,
    pub label: String,
}
// Calendar provenance is portable data already; no calendar operations ship in P02.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CalendarSource {
    pub kind: CalendarSourceKind,
    pub key: String,
    pub source_id: Uuid,
    pub rule_id: Uuid,
    pub uid: String,
    pub occurrence_key: String,
    pub start: String,
    pub end: String,
    pub timezone: String,
    pub sync_state: String,
    pub managed_fields: Vec<String>,
    pub last_applied_fields: Map<String, Value>,
    pub last_applied_content_hash: String,
    pub detached: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CalendarSourceKind {
    CalendarRule,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct Task {
    pub schema_version: u32,
    pub id: Uuid,
    pub project_id: Uuid,
    pub parent_task_id: Option<Uuid>,
    pub title: String,
    pub description: String,
    /// Plain-text result of completed work; absent in historical v2 records.
    #[serde(default)]
    pub outcome: String,
    pub status: TaskStatus,
    pub priority: Priority,
    pub planned_on: Option<String>,
    pub due: Option<Due>,
    pub tags: Vec<String>,
    pub checklist: Vec<ChecklistItem>,
    pub file_links: Vec<FileLink>,
    pub source: Option<CalendarSource>,
    pub created_at: Option<String>,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub deleted_at: Option<String>,
    pub revision: u64,
    pub extensions: Map<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Available,
    Unavailable,
    ReadOnly,
    SchemaUnsupported,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub path: String,
    pub code: ErrorCode,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = project_view_fields)]
pub struct ProjectView {
    pub project: Option<Project>,
    pub project_id: Uuid,
    pub canonical_path: String,
    /// Portable hierarchy for a project without a local folder mapping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_project_id: Option<Uuid>,
    pub name: String,
    pub availability: Availability,
    pub etag: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct ProjectsList {
    pub projects: Vec<ProjectView>,
    pub personal_project_id: Option<Uuid>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct TaskView {
    pub task: Task,
    pub etag: String,
    pub availability: Availability,
    pub committed: bool,
    pub index_pending: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct TasksList {
    pub tasks: Vec<TaskView>,
    pub diagnostics: Vec<Diagnostic>,
    pub next_cursor: Option<String>,
    /// Optimistic snapshot for reordering one healthy, explicitly selected project.
    pub order_etag: Option<String>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskPlacement {
    Before,
    After,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReorderTask {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub task_id: Uuid,
    pub target_task_id: Uuid,
    pub placement: TaskPlacement,
    pub expected_order_etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskOrderResult {
    pub project_id: Uuid,
    pub order_etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Empty {}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectId {
    pub project_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectProject {
    pub request_id: Uuid,
    pub path: String,
    pub name: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetTask {
    pub project_id: Uuid,
    pub task_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListTasks {
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub project_ids: Vec<Uuid>,
    #[serde(default)]
    pub statuses: Vec<TaskStatus>,
    #[serde(default)]
    pub priorities: Vec<Priority>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub query: Option<String>,
    pub planned_from: Option<String>,
    pub planned_to: Option<String>,
    pub due_from: Option<String>,
    pub due_to: Option<String>,
    pub has_dates: Option<bool>,
    #[serde(default)]
    pub include_deleted: bool,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub include_done: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTask {
    pub request_id: Uuid,
    pub project_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<Uuid>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub priority: Priority,
    pub planned_on: Option<String>,
    pub due: Option<Due>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub checklist: Vec<ChecklistItem>,
    #[serde(default)]
    pub file_links: Vec<FileLink>,
    #[serde(default)]
    pub extensions: Map<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = nonnull_patch)]
pub struct TaskPatch {
    #[serde(
        default,
        deserialize_with = "nullable_patch",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_task_id: Option<Option<Uuid>>,
    #[serde(default, deserialize_with = "nonnull")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "nonnull")]
    pub status: Option<TaskStatus>,
    #[serde(default, deserialize_with = "nonnull")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "nonnull")]
    pub outcome: Option<String>,
    #[serde(default, deserialize_with = "nonnull")]
    pub priority: Option<Priority>,
    #[serde(
        default,
        deserialize_with = "nullable_patch",
        skip_serializing_if = "Option::is_none"
    )]
    pub planned_on: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "nullable_patch",
        skip_serializing_if = "Option::is_none"
    )]
    pub due: Option<Option<Due>>,
    #[serde(default, deserialize_with = "nonnull")]
    pub tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "nonnull")]
    pub checklist: Option<Vec<ChecklistItem>>,
    #[serde(default, deserialize_with = "nonnull")]
    pub file_links: Option<Vec<FileLink>>,
    #[serde(default, deserialize_with = "nonnull")]
    pub extensions: Option<Map<String, Value>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTask {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub task_id: Uuid,
    pub expected_etag: String,
    pub patch: TaskPatch,
}

fn nullable_patch<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}
fn nonnull<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
fn nonnull_patch(schema: &mut schemars::Schema) {
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, prop) in props.iter_mut() {
            if name == "due" || name == "planned_on" || name == "parent_task_id" {
                continue;
            }
            if prop.get("default").is_some_and(Value::is_null) {
                prop.as_object_mut().unwrap().remove("default");
            }
            if let Some(types) = prop.get_mut("type").and_then(Value::as_array_mut) {
                types.retain(|v| v != "null");
            }
            if let Some(types) = prop.get_mut("anyOf").and_then(Value::as_array_mut) {
                types.retain(|v| v["type"] != "null");
            }
        }
    }
}

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
pub fn schema(v: u32) -> Result<()> {
    if v != 1 {
        Err(ApiError::new(
            ErrorCode::UnsupportedSchema,
            "Неподдерживаемая версия файла",
        ))
    } else {
        Ok(())
    }
}
fn text(value: &str, min: usize, max: usize, field: &str) -> Result<()> {
    let n = value.chars().count();
    if n < min || n > max || value.chars().any(char::is_control) {
        return Err(ApiError::field(
            field,
            "Некорректная длина текста или управляющие символы",
        ));
    }
    Ok(())
}
pub fn timestamp(value: &str) -> Result<()> {
    if !value.ends_with('Z') || DateTime::parse_from_rfc3339(value).is_err() {
        Err(ApiError::field(
            "timestamp",
            "Ожидается UTC timestamp RFC3339 с Z",
        ))
    } else {
        Ok(())
    }
}
fn date(value: &str) -> Result<()> {
    if value.len() != 10 || NaiveDate::parse_from_str(value, "%Y-%m-%d").is_err() {
        Err(ApiError::field("date", "Некорректная дата YYYY-MM-DD"))
    } else {
        Ok(())
    }
}
impl Project {
    pub fn new(name: String) -> Self {
        let time = now();
        Self {
            schema_version: 1,
            id: Uuid::new_v4(),
            name,
            description: String::new(),
            created_at: time.clone(),
            updated_at: time,
            archived_at: None,
            revision: 1,
        }
    }
    pub fn validate(&self) -> Result<()> {
        schema(self.schema_version)?;
        text(&self.name, 1, 120, "name")?;
        if self.name.trim() != self.name
            || self.description.chars().count() > 4000
            || self.revision == 0
        {
            return Err(ApiError::field("project", "Некорректный проект"));
        }
        timestamp(&self.created_at)?;
        timestamp(&self.updated_at)?;
        if let Some(v) = &self.archived_at {
            timestamp(v)?;
        }
        Ok(())
    }
}
impl Registry {
    pub fn validate(&self) -> Result<()> {
        schema(self.schema_version)?;
        if self.revision == 0
            || !self
                .projects
                .iter()
                .any(|p| p.project_id == self.personal_project_id)
        {
            return Err(ApiError::field("registry", "Некорректный реестр проектов"));
        }
        let mut ids = HashSet::new();
        let mut paths = HashSet::new();
        for p in &self.projects {
            if !ids.insert(p.project_id)
                || !paths.insert(&p.canonical_path)
                || !std::path::Path::new(&p.canonical_path).is_absolute()
            {
                return Err(ApiError::field("registry", "Повторяющийся проект или путь"));
            }
            timestamp(&p.connected_at)?;
        }
        Ok(())
    }
}
pub const PLANNED_DATES_KEY: &str = "pts.planned_dates";

/// Canonical multi-day planning, falling back to the historical scalar field.
/// The extension is validated with the task and survives older clients/sync.
pub fn task_planned_dates(task: &Task) -> Vec<&str> {
    match task
        .extensions
        .get(PLANNED_DATES_KEY)
        .and_then(Value::as_array)
    {
        Some(values) => values.iter().filter_map(Value::as_str).collect(),
        None => task.planned_on.as_deref().into_iter().collect(),
    }
}

impl Task {
    pub fn from_create(input: CreateTask, id: Uuid) -> Result<Self> {
        let time = now();
        let mut task = Self {
            schema_version: 2,
            id,
            project_id: input.project_id,
            parent_task_id: input.parent_task_id,
            title: input.title.trim().into(),
            description: input.description,
            outcome: input.outcome,
            status: TaskStatus::Todo,
            priority: input.priority,
            planned_on: input.planned_on,
            due: input.due,
            tags: input.tags.into_iter().map(|s| s.trim().into()).collect(),
            checklist: input.checklist,
            file_links: input.file_links,
            source: None,
            created_at: Some(time.clone()),
            updated_at: time,
            completed_at: None,
            deleted_at: None,
            revision: 1,
            extensions: input.extensions,
        };
        if let Some(values) = task
            .extensions
            .get(PLANNED_DATES_KEY)
            .and_then(Value::as_array)
        {
            task.planned_on = values.first().and_then(Value::as_str).map(str::to_owned);
        }
        if let Some(rule) = Recurrence::from_extensions(&task.extensions)? {
            if task
                .extensions
                .get(PLANNED_DATES_KEY)
                .is_some_and(|dates| dates.as_array().is_none_or(|dates| dates.len() > 1))
            {
                return Err(ApiError::field(
                    "planned_on",
                    "У повтора должна быть одна плановая дата",
                ));
            }
            task.set_recurrence_plan(rule.on_or_after(rule.start()?)?);
        }
        task.validate()?;
        task.validate_recurrence_completion_size()?;
        Ok(task)
    }
    pub fn set_recurrence_plan(&mut self, planned: NaiveDate) {
        let planned = planned.to_string();
        if let Some(dates) = self.extensions.get_mut(PLANNED_DATES_KEY) {
            *dates = serde_json::json!([planned]);
        }
        self.planned_on = Some(planned);
    }
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 2 {
            return Err(ApiError::new(
                ErrorCode::UnsupportedSchema,
                "Неподдерживаемая версия задачи",
            ));
        }
        if self.parent_task_id == Some(self.id) {
            return Err(ApiError::field(
                "parent_task_id",
                "Задача не может быть собственной подзадачей",
            ));
        }
        text(&self.title, 1, 300, "title")?;
        if self.title.trim().is_empty() || self.description.len() > 65536 || self.revision == 0 {
            return Err(ApiError::field("task", "Некорректная задача"));
        }
        if self.outcome.len() > 65536 {
            return Err(ApiError::field("outcome", "Итог превышает 64 KiB"));
        }
        if self.id.get_version_num() != 4
            && !(self.id.get_version_num() == 5 && self.source.is_some())
        {
            return Err(ApiError::field(
                "id",
                "Задаче нужен UUIDv4 или календарный UUIDv5",
            ));
        }
        timestamp(&self.updated_at)?;
        if (self.status != TaskStatus::Done && self.completed_at.is_some())
            || (self.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY)
                && self.completed_at.is_none())
        {
            return Err(ApiError::field(
                "completed_at",
                "Дата завершения допустима для выполненной задачи и обязательна для экземпляра повтора",
            ));
        }
        for v in [&self.created_at, &self.completed_at, &self.deleted_at]
            .into_iter()
            .flatten()
        {
            timestamp(v)?;
        }
        if let Some(v) = &self.planned_on {
            date(v)?;
        }
        if let Some(value) = self.extensions.get(PLANNED_DATES_KEY) {
            let values = value.as_array().ok_or_else(|| {
                ApiError::field(
                    "extensions.pts.planned_dates",
                    "Плановые даты должны быть массивом YYYY-MM-DD",
                )
            })?;
            let mut previous: Option<&str> = None;
            for value in values {
                let current = value.as_str().ok_or_else(|| {
                    ApiError::field(
                        "extensions.pts.planned_dates",
                        "Плановая дата должна быть строкой YYYY-MM-DD",
                    )
                })?;
                date(current)?;
                if previous.is_some_and(|previous| previous >= current) {
                    return Err(ApiError::field(
                        "extensions.pts.planned_dates",
                        "Даты должны быть уникальны и отсортированы",
                    ));
                }
                previous = Some(current);
            }
            if self.planned_on.as_deref() != values.first().and_then(Value::as_str) {
                return Err(ApiError::field(
                    "planned_on",
                    "planned_on должен совпадать с первой плановой датой",
                ));
            }
        }
        let generated_occurrence = recurrence::validate_recurrence(self)?;
        if let Some(due) = &self.due {
            match due {
                Due::Date { date: v } => date(v)?,
                Due::Datetime { at, timezone } => {
                    timestamp(at)?;
                    if timezone.parse::<chrono_tz::Tz>().is_err() {
                        return Err(ApiError::field("timezone", "Неизвестный часовой пояс IANA"));
                    }
                }
            }
        }
        if self.tags.len() > 20 || self.checklist.len() > 100 || self.file_links.len() > 20 {
            return Err(ApiError::field("task", "Превышен лимит элементов"));
        }
        let mut tags = HashSet::new();
        for tag in &self.tags {
            text(tag, 1, 40, "tags")?;
            if tag.trim() != tag || !tags.insert(tag.case_fold().collect::<String>()) {
                return Err(ApiError::field(
                    "tags",
                    "Повторяющиеся или неприведённые метки",
                ));
            }
        }
        let mut ids = HashSet::new();
        for item in &self.checklist {
            text(&item.text, 1, 500, "checklist")?;
            if !ids.insert(item.id) {
                return Err(ApiError::field("checklist", "Повторяющийся ID пункта"));
            }
        }
        for link in &self.file_links {
            text(&link.label, 0, 120, "file_links")?;
            let p = std::path::Path::new(&link.path);
            if link.path.is_empty()
                || link.path.contains('\0')
                || link.path.contains('\\')
                || p.is_absolute()
                || p.components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return Err(ApiError::field(
                    "file_links",
                    "Путь должен быть относительным без ..",
                ));
            }
        }
        if let Some(source) = &self.source {
            if source.key.len() != 64
                || !source.key.bytes().all(|b| b.is_ascii_hexdigit())
                || source.last_applied_content_hash.len() != 64
                || !source
                    .last_applied_content_hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
                || source.uid.is_empty()
                || source.occurrence_key.is_empty()
            {
                return Err(ApiError::field(
                    "source",
                    "Некорректное календарное происхождение",
                ));
            }
            timestamp(&source.start)?;
            timestamp(&source.end)?;
            if source.timezone.parse::<chrono_tz::Tz>().is_err() {
                return Err(ApiError::field(
                    "source.timezone",
                    "Неизвестный часовой пояс",
                ));
            }
            let allowed = [
                "title",
                "description",
                "planned_on",
                "due",
                "priority",
                "tags",
                "checklist",
            ];
            let mut fields = HashSet::new();
            for field in &source.managed_fields {
                if !allowed.contains(&field.as_str()) || !fields.insert(field) {
                    return Err(ApiError::field(
                        "source.managed_fields",
                        "Некорректное управляемое поле",
                    ));
                }
            }
        }
        if self
            .extensions
            .get("pts.from_agent")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err(ApiError::field(
                "extensions.pts.from_agent",
                "Пометка «Задача от агента» должна быть boolean",
            ));
        }
        for key in ["pts.requires_user", "ltt.requires_user"] {
            if self
                .extensions
                .get(key)
                .is_some_and(|value| !value.is_boolean())
            {
                return Err(ApiError::field(
                    &format!("extensions.{key}"),
                    "Пометка «Задача для пользователя» должна быть boolean",
                ));
            }
        }
        if self
            .extensions
            .get("pts.idea")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err(ApiError::field(
                "extensions.pts.idea",
                "Пометка «Идея» должна быть boolean",
            ));
        }
        if self.extensions.get("pts.idea").and_then(Value::as_bool) == Some(true)
            && task_extension_flag(&self.extensions, "inactive") == Some(true)
        {
            return Err(ApiError::field(
                "extensions",
                "Задача не может одновременно быть неактивной и идеей",
            ));
        }
        let extensions_size = if generated_occurrence {
            let ordinary: BTreeMap<_, _> = self
                .extensions
                .iter()
                .filter(|(key, _)| key.as_str() != RECURRENCE_OCCURRENCE_KEY)
                .collect();
            serde_json::to_vec(&ordinary).unwrap().len()
        } else {
            serde_json::to_vec(&self.extensions).unwrap().len()
        };
        if extensions_size > TASK_EXTENSIONS_LIMIT {
            return Err(ApiError::field("extensions", "Расширения превышают 16 KiB"));
        }
        if serde_json::to_vec(self).unwrap().len() > TASK_JSON_LIMIT {
            return Err(ApiError::field("task", "Файл задачи превышает 256 KiB"));
        }
        Ok(())
    }
    pub fn apply(&mut self, patch: TaskPatch) -> Result<()> {
        // Historical completed tasks may lack an outcome. Require one for new
        // completion, and never erase an existing completed result accidentally.
        let next_status = patch.status.as_ref().unwrap_or(&self.status);
        let next_outcome = patch.outcome.as_deref().unwrap_or(&self.outcome);
        if *next_status == TaskStatus::Done
            && (self.status != TaskStatus::Done || !self.outcome.trim().is_empty())
            && next_outcome.trim().is_empty()
        {
            return Err(ApiError::field(
                "outcome",
                "Заполните итог перед завершением задачи",
            ));
        }
        let changed = serde_json::to_value(&patch)
            .unwrap()
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, v)| !v.is_null() || *k == "due" || *k == "planned_on")
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        if let Some(source) = &mut self.source {
            source
                .managed_fields
                .retain(|field| !changed.contains(field));
        }
        if let Some(parent_task_id) = patch.parent_task_id {
            self.parent_task_id = parent_task_id;
        }
        if let Some(description) = patch.description {
            self.description = description;
        }
        if let Some(outcome) = patch.outcome {
            self.outcome = outcome;
        }
        if let Some(priority) = patch.priority {
            self.priority = priority;
        }
        if let Some(planned_on) = patch.planned_on {
            // An explicit legacy scalar edit replaces planning, unrelated edits
            // never discard the multi-date extension.
            if patch
                .extensions
                .as_ref()
                .is_none_or(|values| !values.contains_key(PLANNED_DATES_KEY))
            {
                self.extensions.remove(PLANNED_DATES_KEY);
            }
            self.planned_on = planned_on;
        }
        if let Some(due) = patch.due {
            self.due = due;
        }
        if let Some(tags) = patch.tags {
            self.tags = tags.into_iter().map(|s| s.trim().to_owned()).collect();
        }
        if let Some(checklist) = patch.checklist {
            self.checklist = checklist;
        }
        if let Some(file_links) = patch.file_links {
            self.file_links = file_links;
        }
        if let Some(extensions) = patch.extensions {
            if let Some(values) = extensions.get(PLANNED_DATES_KEY).and_then(Value::as_array) {
                self.planned_on = values.first().and_then(Value::as_str).map(str::to_owned);
            }
            self.extensions = extensions;
        }
        if let Some(title) = patch.title {
            self.title = title;
        }
        if let Some(status) = patch.status {
            if status == TaskStatus::Done && self.status != TaskStatus::Done {
                self.completed_at = Some(now());
            } else if status != TaskStatus::Done {
                self.completed_at = None;
            }
            self.status = status;
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| ApiError::field("revision", "Исчерпан счётчик revision"))?;
        self.updated_at = now();
        self.validate()?;
        self.validate_recurrence_completion_size()
    }
}

/// Reject duplicate keys at every nesting level, before DTO decoding.
pub fn strict_json(bytes: &[u8]) -> Result<Value> {
    struct Strict(Value);
    impl<'de> Deserialize<'de> for Strict {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            struct Visitor;
            impl<'de> serde::de::Visitor<'de> for Visitor {
                type Value = Strict;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    write!(f, "JSON with unique keys")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    mut m: A,
                ) -> std::result::Result<Strict, A::Error> {
                    let mut out = Map::new();
                    while let Some((k, v)) = m.next_entry::<String, Strict>()? {
                        if out.insert(k, v.0).is_some() {
                            return Err(serde::de::Error::custom("duplicate JSON key"));
                        }
                    }
                    Ok(Strict(Value::Object(out)))
                }
                fn visit_seq<A: serde::de::SeqAccess<'de>>(
                    self,
                    mut a: A,
                ) -> std::result::Result<Strict, A::Error> {
                    let mut out = Vec::new();
                    while let Some(v) = a.next_element::<Strict>()? {
                        out.push(v.0);
                    }
                    Ok(Strict(Value::Array(out)))
                }
                fn visit_bool<E: serde::de::Error>(
                    self,
                    v: bool,
                ) -> std::result::Result<Strict, E> {
                    Ok(Strict(v.into()))
                }
                fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Strict, E> {
                    Ok(Strict(v.into()))
                }
                fn visit_string<E: serde::de::Error>(
                    self,
                    v: String,
                ) -> std::result::Result<Strict, E> {
                    Ok(Strict(v.into()))
                }
                fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Strict, E> {
                    Ok(Strict(v.into()))
                }
                fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Strict, E> {
                    Ok(Strict(v.into()))
                }
                fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Strict, E> {
                    serde_json::Number::from_f64(v)
                        .map(|n| Strict(Value::Number(n)))
                        .ok_or_else(|| E::custom("invalid number"))
                }
                fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                    Ok(Strict(Value::Null))
                }
                fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                    Ok(Strict(Value::Null))
                }
            }
            d.deserialize_any(Visitor)
        }
    }
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value =
        Strict::deserialize(&mut decoder).map_err(|e| ApiError::field("json", &e.to_string()))?;
    decoder
        .end()
        .map_err(|e| ApiError::field("json", &e.to_string()))?;
    Ok(value.0)
}
pub fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|e| ApiError::field("params", &e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn planned_dates_validate_and_preserve_unrelated_changes() {
        let create = decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Plan","extensions":{"pts.planned_dates":["2026-12-01","2026-12-03"]}})).unwrap();
        let mut task = Task::from_create(create, Uuid::new_v4()).unwrap();
        assert_eq!(task.planned_on.as_deref(), Some("2026-12-01"));
        assert_eq!(task_planned_dates(&task), vec!["2026-12-01", "2026-12-03"]);
        task.apply(decode(serde_json::json!({"description":"Edited by an old client"})).unwrap())
            .unwrap();
        assert_eq!(task_planned_dates(&task).len(), 2);
        let round_trip: Task =
            serde_json::from_value(serde_json::to_value(&task).unwrap()).unwrap();
        round_trip.validate().unwrap();
        task.apply(decode(serde_json::json!({"planned_on":"2026-12-05"})).unwrap())
            .unwrap();
        assert!(!task.extensions.contains_key(PLANNED_DATES_KEY));
        assert_eq!(task_planned_dates(&task), vec!["2026-12-05"]);
        task.apply(
            decode(
                serde_json::json!({"extensions":{"pts.planned_dates":["2026-12-06","2026-12-07"]}}),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(task.planned_on.as_deref(), Some("2026-12-06"));
        task.apply(decode(serde_json::json!({"planned_on":null})).unwrap())
            .unwrap();
        assert!(task_planned_dates(&task).is_empty());
    }
    #[test]
    fn planned_dates_reject_invalid_noncanonical_values() {
        for dates in [
            serde_json::json!(null),
            serde_json::json!("2026-12-01"),
            serde_json::json!([1]),
            serde_json::json!(["2026-02-30"]),
            serde_json::json!(["2026-12-01", "2026-12-01"]),
            serde_json::json!(["2026-12-03", "2026-12-01"]),
        ] {
            let create = decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Plan","extensions":{"pts.planned_dates":dates}})).unwrap();
            assert!(Task::from_create(create, Uuid::new_v4()).is_err());
        }
    }
    #[test]
    fn title_updates_preserve_spaces_and_validate_raw_length() {
        let create = decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Title"})).unwrap();
        let mut task = Task::from_create(create, Uuid::new_v4()).unwrap();
        task.apply(decode(serde_json::json!({"title":"  Title  "})).unwrap())
            .unwrap();
        assert_eq!(task.title, "  Title  ");
        task.validate().unwrap();
        for title in ["   ".to_owned(), format!(" {} ", "😀".repeat(299))] {
            let mut next = task.clone();
            assert!(
                next.apply(decode(serde_json::json!({"title":title})).unwrap())
                    .is_err()
            );
        }
        task.apply(decode(serde_json::json!({"title":"😀".repeat(300)})).unwrap())
            .unwrap();
        assert_eq!(task.title.chars().count(), 300);
    }
    #[test]
    fn ideas_are_boolean_and_exclusive_with_effective_inactivity() {
        for extensions in [
            serde_json::json!({"pts.idea": "true"}),
            serde_json::json!({"pts.idea": null}),
            serde_json::json!({"pts.idea": true, "pts.inactive": true}),
            serde_json::json!({"pts.idea": true, "ltt.inactive": true}),
        ] {
            let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Idea","extensions":extensions})).unwrap();
            assert!(Task::from_create(input, Uuid::new_v4()).is_err());
        }
        for extensions in [
            serde_json::json!({}),
            serde_json::json!({"pts.idea": false, "ltt.inactive": true}),
            serde_json::json!({"pts.idea": true}),
            serde_json::json!({"pts.idea": true, "ltt.inactive": true, "pts.inactive": false}),
            serde_json::json!({"pts.idea": true, "pts.inactive": "legacy invalid value"}),
        ] {
            let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Idea","extensions":extensions})).unwrap();
            assert!(Task::from_create(input, Uuid::new_v4()).is_ok());
        }
    }
    #[test]
    fn agent_origin_is_an_optional_independent_boolean() {
        for value in [serde_json::json!(true), serde_json::json!(false)] {
            let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Agent","extensions":{"pts.from_agent":value,"pts.requires_user":true,"pts.idea":true}})).unwrap();
            assert!(Task::from_create(input, Uuid::new_v4()).is_ok());
        }
        for value in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(1),
        ] {
            let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Agent","extensions":{"pts.from_agent":value}})).unwrap();
            assert!(Task::from_create(input, Uuid::new_v4()).is_err());
        }
    }
    #[test]
    fn legacy_extension_flags_preserve_existing_tasks() {
        let mut flags = serde_json::json!({"ltt.inactive": true, "ltt.requires_user": true})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(task_extension_flag(&flags, "inactive"), Some(true));
        assert_eq!(task_extension_flag(&flags, "requires_user"), Some(true));
        flags.insert("pts.inactive".into(), serde_json::json!(false));
        assert_eq!(task_extension_flag(&flags, "inactive"), Some(false));
        for key in ["ltt.requires_user", "pts.requires_user"] {
            let mut create = serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Legacy","extensions":{}});
            create["extensions"][key] = serde_json::json!("true");
            assert!(Task::from_create(decode(create).unwrap(), Uuid::new_v4()).is_err());
        }
    }

    #[test]
    fn duplicate_keys_at_any_depth_and_unknown_fields_rejected() {
        assert!(strict_json(br#"{"extensions":{"a":1,"a":2}}"#).is_err());
        let value = serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"ok","actor":"admin"});
        assert!(decode::<CreateTask>(value).is_err());
    }
    #[test]
    fn title_casefold_tags_dates_and_status_consistency() {
        let mut create:CreateTask=decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"  Тест  ","tags":["Straße","STRASSE"]})).unwrap();
        assert!(Task::from_create(create.clone(), Uuid::new_v4()).is_err());
        create.tags.clear();
        create.planned_on = Some("2026-02-30".into());
        assert!(Task::from_create(create.clone(), Uuid::new_v4()).is_err());
        create.planned_on = None;
        let mut task = Task::from_create(create, Uuid::new_v4()).unwrap();
        task.status = TaskStatus::Done;
        assert!(task.validate().is_err());
    }
    #[test]
    fn outcome_rules_preserve_historical_done_and_validate_utf8_limit() {
        let create = || {
            decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Outcome"})).unwrap()
        };
        let mut task = Task::from_create(create(), Uuid::new_v4()).unwrap();
        let patch = |value| decode::<TaskPatch>(value).unwrap();
        assert!(
            task.apply(patch(
                serde_json::json!({"status":"done","outcome":" \n\t"})
            ))
            .is_err()
        );
        assert_eq!(task.status, TaskStatus::Todo);
        task.apply(patch(
            serde_json::json!({"status":"done","outcome":"Результат проверен"}),
        ))
        .unwrap();
        assert!(
            task.apply(patch(serde_json::json!({"outcome":"  "})))
                .is_err()
        );
        task.apply(patch(serde_json::json!({"status":"todo"})))
            .unwrap();
        assert_eq!(task.outcome, "Результат проверен");
        assert!(task.completed_at.is_none());
        task.apply(patch(serde_json::json!({"status":"done"})))
            .unwrap();
        let mut historical = serde_json::to_value(&task).unwrap();
        historical.as_object_mut().unwrap().remove("outcome");
        let mut historical: Task = decode(historical).unwrap();
        historical.validate().unwrap();
        historical
            .apply(patch(serde_json::json!({"description":"Historical edit"})))
            .unwrap();
        assert_eq!(historical.status, TaskStatus::Done);
        assert_eq!(historical.outcome, "");
        historical
            .apply(patch(serde_json::json!({"status":"todo"})))
            .unwrap();
        assert!(
            historical
                .apply(patch(serde_json::json!({"status":"done"})))
                .is_err()
        );
        assert!(decode::<TaskPatch>(serde_json::json!({"outcome":null})).is_err());
        let mut input = create();
        input.outcome = "я".repeat(32768);
        Task::from_create(input.clone(), Uuid::new_v4()).unwrap();
        input.outcome.push('я');
        assert!(Task::from_create(input, Uuid::new_v4()).is_err());
    }
    #[test]
    fn saved_schema_requires_nullable_fields() {
        let schema = schemars::schema_for!(Task);
        let value = serde_json::to_value(schema).unwrap();
        assert!(
            value["required"]
                .as_array()
                .unwrap()
                .contains(&Value::String("source".into()))
        );
        assert!(
            value["properties"]["source"]["anyOf"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["type"] == "null")
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MutateTask {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub task_id: Uuid,
    pub expected_etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyTask {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub task_id: Uuid,
    pub expected_etag: String,
    pub target_project_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveTask {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub task_id: Uuid,
    pub expected_etag: String,
    pub target_project_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DashboardQuery {
    #[serde(default = "today_view")]
    pub view: String,
    pub date: Option<String>,
    #[serde(default = "utc_zone")]
    pub timezone: String,
    #[serde(default)]
    pub project_ids: Vec<Uuid>,
    #[serde(default)]
    pub include_archived: bool,
    pub filters: Option<ListTasks>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}
fn today_view() -> String {
    "today".into()
}
fn utc_zone() -> String {
    String::new()
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DashboardSection {
    pub key: String,
    pub tasks: Vec<TaskView>,
    pub count: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Dashboard {
    pub sections: Vec<DashboardSection>,
    pub total: usize,
    pub partial: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessProfile {
    pub id: Uuid,
    pub name: String,
    pub project_ids: Vec<Uuid>,
    #[serde(default)]
    pub auto_add_projects: bool,
    pub write: bool,
    pub project_context: bool,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = require_fields)]
pub struct ProfileView {
    pub profile: AccessProfile,
    pub etag: String,
    pub last_used_at: Option<String>,
    pub last_error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessList {
    pub profiles: Vec<ProfileView>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessCreate {
    pub request_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub project_ids: Vec<Uuid>,
    #[serde(default)]
    pub auto_add_projects: bool,
    #[serde(default)]
    pub write: bool,
    #[serde(default)]
    pub project_context: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessUpdate {
    pub request_id: Uuid,
    pub profile_id: Uuid,
    pub expected_etag: String,
    pub name: String,
    pub project_ids: Vec<Uuid>,
    #[serde(default)]
    pub auto_add_projects: bool,
    pub write: bool,
    pub project_context: bool,
    pub enabled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessRevoke {
    pub request_id: Uuid,
    pub profile_id: Uuid,
    pub expected_etag: String,
}
