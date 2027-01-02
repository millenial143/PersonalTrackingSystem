use super::*;
use std::collections::{HashMap, HashSet};

const MAX_ORDER_FILE: usize = 1024 * 1024;
const MAX_ORDER_IDS: usize = 20000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TaskOrder {
    schema_version: u32,
    project_id: Uuid,
    task_ids: Vec<Uuid>,
}

pub(super) fn validate_order(raw: &[u8], project_id: Uuid) -> Result<TaskOrder> {
    if raw.len() > MAX_ORDER_FILE {
        return Err(ApiError::field(
            "task_order",
            "Порядок задач превышает 1 MiB",
        ));
    }
    let order: TaskOrder = decode(strict_json(raw)?)?;
    schema(order.schema_version)?;
    if order.project_id != project_id {
        return Err(ApiError::field(
            "project_id",
            "Файл порядка относится к другому проекту",
        ));
    }
    if order.task_ids.len() > MAX_ORDER_IDS
        || order.task_ids.iter().copied().collect::<HashSet<_>>().len() != order.task_ids.len()
    {
        return Err(ApiError::field(
            "task_ids",
            "Порядок должен содержать не более 20000 уникальных ID",
        ));
    }
    Ok(order)
}

fn read_order(dir: &Path, project_id: Uuid) -> Result<(Option<TaskOrder>, Option<String>)> {
    let path = dir.join("task-order.json");
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let raw = read_limit(&path, MAX_ORDER_FILE)?;
            Ok((Some(validate_order(&raw, project_id)?), Some(hash(&raw))))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((None, None)),
        Err(error) => Err(io(error)),
    }
}

fn snapshot_etag(raw_etag: Option<&str>, tasks: &[TaskView]) -> String {
    // Include all tasks, including filtered-out and deleted ones. A status change
    // or an unseen page changing invalidates a drag captured from an older list.
    let mut snapshot = tasks
        .iter()
        .map(|view| (view.task.id, &view.etag))
        .collect::<Vec<_>>();
    snapshot.sort_by_key(|item| item.0);
    hash(&serde_json::to_vec(&(raw_etag, snapshot)).unwrap())
}

fn completed(task: &Task) -> bool {
    matches!(task.status, TaskStatus::Done | TaskStatus::Canceled)
}

fn merged_ids(order: Option<&TaskOrder>, tasks: &[TaskView]) -> Vec<Uuid> {
    let mut ids = order
        .map(|value| value.task_ids.clone())
        .unwrap_or_default();
    let known = ids.iter().copied().collect::<HashSet<_>>();
    let mut new_tasks = tasks
        .iter()
        .filter(|view| !known.contains(&view.task.id))
        .collect::<Vec<_>>();
    if order.is_some() {
        // After the first manual move, new tasks append rather than jumping ahead
        // because of a deadline or status. No extra write is needed on creation.
        new_tasks.sort_by(|a, b| {
            a.task
                .created_at
                .cmp(&b.task.created_at)
                .then(a.task.id.cmp(&b.task.id))
        });
    } else {
        new_tasks.sort_by(|a, b| compare_tasks(a, b));
    }
    ids.extend(new_tasks.into_iter().map(|view| view.task.id));
    ids
}

impl Store {
    pub(super) fn order_project_list(
        &self,
        project_id: Uuid,
        tasks: &mut [TaskView],
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Option<String>> {
        let (_, _, dir) = self.checked_project(project_id)?;
        let (order, raw_etag) = match read_order(&dir, project_id) {
            Ok(value) => value,
            Err(error) => {
                diagnostics.push(Diagnostic {
                    path: dir.join("task-order.json").to_string_lossy().into_owned(),
                    code: error.code,
                    message: error.message,
                });
                return Ok(None);
            }
        };
        if let Some(order) = &order {
            let ranks = merged_ids(Some(order), tasks)
                .into_iter()
                .enumerate()
                .map(|(index, id)| (id, index))
                .collect::<HashMap<_, _>>();
            tasks.sort_by(|a, b| {
                completed(&a.task)
                    .cmp(&completed(&b.task))
                    .then(ranks[&a.task.id].cmp(&ranks[&b.task.id]))
            });
        }
        // Keep readable tasks visible, but do not reorder an incomplete snapshot.
        Ok(diagnostics
            .is_empty()
            .then(|| snapshot_etag(raw_etag.as_deref(), tasks)))
    }

    fn order_snapshot(&self, project_id: Uuid) -> Result<Vec<TaskView>> {
        let mut tasks = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let input: ListTasks = decode(json!({
                "project_id": project_id, "include_done": true,
                "include_deleted": true, "limit": 500, "cursor": cursor,
            }))?;
            let page: TasksList = decode(self.list_page(input)?)?;
            if !page.diagnostics.is_empty() {
                return Err(ApiError::new(
                    ErrorCode::RecoveryRequired,
                    "Исправьте ошибки файлов проекта перед изменением порядка",
                ));
            }
            tasks.extend(page.tasks);
            cursor = page.next_cursor;
            if cursor.is_none() {
                return Ok(tasks);
            }
        }
    }

    pub(super) fn validate_reorder_snapshot(&self, input: ReorderTask) -> Result<()> {
        let (_, _, dir) = self.checked_project(input.project_id)?;
        let (_, raw_etag) = read_order(&dir, input.project_id)?;
        let tasks = self.order_snapshot(input.project_id)?;
        if snapshot_etag(raw_etag.as_deref(), &tasks) != input.expected_order_etag {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Порядок или задачи проекта изменились. Обновите список и повторите перемещение",
            ));
        }
        Self::validate_move(&input, &tasks)
    }

    fn validate_move(input: &ReorderTask, tasks: &[TaskView]) -> Result<()> {
        if input.task_id == input.target_task_id {
            return Err(ApiError::field("target_task_id", "Выберите другую задачу"));
        }
        let source = tasks
            .iter()
            .find(|view| view.task.id == input.task_id)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::NotFound,
                    "Перемещаемая задача отсутствует в проекте",
                )
            })?;
        let target = tasks
            .iter()
            .find(|view| view.task.id == input.target_task_id)
            .ok_or_else(|| {
                ApiError::new(ErrorCode::NotFound, "Целевая задача отсутствует в проекте")
            })?;
        if source.task.deleted_at.is_some() || target.task.deleted_at.is_some() {
            return Err(ApiError::field(
                "task_id",
                "Задачи из корзины нельзя перемещать",
            ));
        }
        if completed(&source.task) != completed(&target.task) {
            return Err(ApiError::field(
                "target_task_id",
                "Перемещайте задачи внутри одной группы: открытые или завершённые",
            ));
        }
        Ok(())
    }

    pub(super) fn reorder_task(&self, input: ReorderTask) -> Result<Value> {
        let dir = self.checked_write(input.project_id)?;
        let _guard = project_lock(&dir)?;
        self.transact("tasks.reorder", json!(input), input.request_id, || {
            let (order, raw_etag) = read_order(&dir, input.project_id)?;
            let tasks = self.order_snapshot(input.project_id)?;
            if snapshot_etag(raw_etag.as_deref(), &tasks) != input.expected_order_etag {
                return Err(ApiError::new(ErrorCode::Conflict,
                    "Порядок или задачи проекта изменились. Обновите список и повторите перемещение"));
            }
            Self::validate_move(&input, &tasks)?;
            let mut ids = merged_ids(order.as_ref(), &tasks);
            ids.retain(|id| *id != input.task_id);
            let index = ids.iter().position(|id| *id == input.target_task_id).unwrap();
            ids.insert(index + usize::from(input.placement == TaskPlacement::After), input.task_id);
            let order = TaskOrder { schema_version: 1, project_id: input.project_id, task_ids: ids };
            // Compact JSON keeps the maximum 20000 IDs well below the journal cap.
            let mut data = serde_json::to_vec(&order).unwrap();
            data.push(b'\n');
            validate_order(&data, input.project_id)?;
            let result = TaskOrderResult { project_id: input.project_id,
                order_etag: snapshot_etag(Some(&hash(&data)), &tasks) };
            Ok((Target::TaskOrder { project_id: input.project_id }, raw_etag, data, json!(result)))
        })
    }
}
