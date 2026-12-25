use super::*;
use serde_json::json;
use std::collections::BTreeSet;

pub type Projection = BTreeMap<String, Value>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub id: Uuid,
    pub from: Uuid,
    pub to: Uuid,
    pub root: Uuid,
    pub at: String,
    pub links: BTreeMap<Uuid, Vec<FileLink>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkProof {
    pub task: Uuid,
    pub index: usize,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub members: Vec<Uuid>,
    pub scope: Vec<String>,
    pub source_order: Vec<Uuid>,
    pub target_order: Vec<Uuid>,
    pub after: Projection,
    pub links: Vec<LinkProof>,
}

pub fn task_key(project: Uuid, task: Uuid) -> String {
    format!("task:{project}/{task}")
}

fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}

fn portable_task(value: &Value) -> Result<Task> {
    if serde_json::to_vec(value).map_or(true, |v| v.len() > TASK_JSON_LIMIT) {
        return Err(conflict("Запись задачи превышает 256 KiB"));
    }
    let mut portable = value.clone();
    if let Some(outcome) = portable.as_object_mut().and_then(|v| v.remove("outcome"))
        && outcome.as_str().is_none_or(|v| v.len() > 65536)
    {
        return Err(conflict("Некорректный итог задачи"));
    }
    let task: Task =
        serde_json::from_value(portable).map_err(|_| conflict("Некорректная запись задачи"))?;
    task.validate()?;
    Ok(task)
}

fn tasks(projection: &Projection, project: Uuid) -> Result<BTreeMap<Uuid, Task>> {
    let prefix = format!("task:{project}/");
    let mut result = BTreeMap::new();
    for (key, value) in projection.range(prefix.clone()..) {
        if !key.starts_with(&prefix) {
            break;
        }
        let task = portable_task(value)?;
        if *key != task_key(task.project_id, task.id) {
            return Err(conflict("Адрес задачи не совпадает с записью"));
        }
        result.insert(task.id, task);
    }
    Ok(result)
}

fn history(task: &Task) -> Option<Uuid> {
    task.extensions
        .get(RECURRENCE_OCCURRENCE_KEY)?
        .get("series_id")?
        .as_str()?
        .parse()
        .ok()
}

fn closure(source: &BTreeMap<Uuid, Task>, root: Uuid) -> Result<Vec<Uuid>> {
    let root = source.get(&root).ok_or_else(|| {
        ApiError::new(ErrorCode::NotFound, "Задача не найдена в исходном проекте")
    })?;
    if root.deleted_at.is_some() || history(root).is_some() {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            "Задача в корзине или запись истории повтора",
        ));
    }
    let mut children = BTreeMap::<_, Vec<_>>::new();
    for task in source.values() {
        if let Some(parent) = task.parent_task_id {
            children.entry(parent).or_default().push(task.id);
        }
        if let Some(series) = history(task) {
            children.entry(series).or_default().push(task.id);
        }
    }
    let mut stack = vec![root.id];
    let mut members = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !members.insert(id) {
            continue;
        }
        if let Some(children) = children.get(&id) {
            stack.extend(children);
        }
    }
    Ok(members.into_iter().collect())
}

pub fn members(before: &Projection, intent: &Intent) -> Result<Vec<Uuid>> {
    closure(&tasks(before, intent.from)?, intent.root)
}

fn merged_order(before: &Projection, key: &str, tasks: &BTreeMap<Uuid, Task>) -> Result<Vec<Uuid>> {
    let existing = before.get(key);
    let mut ids: Vec<Uuid> = existing
        .map(|order| serde_json::from_value(order["ids"].clone()))
        .transpose()
        .map_err(|_| conflict("Некорректный порядок задач"))?
        .unwrap_or_default();
    let mut known = BTreeSet::new();
    for id in &ids {
        if !known.insert(*id) || !tasks.get(id).is_some_and(|task| history(task).is_none()) {
            return Err(conflict(
                "Порядок ссылается на отсутствующую задачу или историю",
            ));
        }
    }
    let mut remaining: Vec<_> = tasks
        .values()
        .filter(|task| !known.contains(&task.id) && history(task).is_none())
        .collect();
    if existing.is_some() {
        remaining.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    } else {
        remaining.sort_by(|a, b| compare_tasks(a, b));
    }
    ids.extend(remaining.into_iter().map(|task| task.id));
    Ok(ids)
}

pub fn plan(before: &Projection, intent: &Intent) -> Result<Plan> {
    if intent.from == intent.to || chrono::DateTime::parse_from_rfc3339(&intent.at).is_err() {
        return Err(ApiError::field(
            "target_project_id",
            "Требуется другой проект и корректное время переноса",
        ));
    }
    let source = tasks(before, intent.from)?;
    let target = tasks(before, intent.to)?;
    let members = closure(&source, intent.root)?;
    let member_set: BTreeSet<_> = members.iter().copied().collect();
    if members.iter().any(|id| target.contains_key(id)) {
        return Err(conflict("В целевом проекте уже есть переносимый UUID"));
    }
    if target
        .values()
        .filter(|task| history(task).is_none())
        .count()
        + members
            .iter()
            .filter(|id| history(&source[*id]).is_none())
            .count()
        > 20_000
    {
        return Err(ApiError::field(
            "target_project_id",
            "Лимит проекта: 20000 задач",
        ));
    }
    if intent.links.keys().any(|id| !member_set.contains(id)) {
        return Err(conflict("Файловая ссылка вне переносимой группы"));
    }
    let from_order = format!("order:{}", intent.from);
    let to_order = format!("order:{}", intent.to);
    let source_order = merged_order(before, &from_order, &source)?;
    let target_order = merged_order(before, &to_order, &target)?;
    let mut scope = BTreeSet::from([from_order.clone(), to_order.clone()]);
    scope.extend(source.keys().map(|id| task_key(intent.from, *id)));
    scope.extend(
        target
            .keys()
            .chain(members.iter())
            .map(|id| task_key(intent.to, *id)),
    );
    let mut after: Projection = scope
        .iter()
        .filter_map(|key| before.get(key).map(|v| (key.clone(), v.clone())))
        .collect();
    let mut links = Vec::new();
    for id in &members {
        let task = &source[id];
        let mut value = after.remove(&task_key(intent.from, *id)).unwrap();
        value["project_id"] = json!(intent.to);
        if *id == intent.root {
            value["parent_task_id"] = Value::Null;
        }
        if history(task).is_none() {
            value["revision"] = json!(
                task.revision
                    .checked_add(1)
                    .ok_or_else(|| conflict("Исчерпан счётчик версии задачи"))?
            );
            value["updated_at"] = json!(intent.at);
        }
        let rebased = intent.links.get(id).map_or(&[][..], Vec::as_slice);
        if rebased.len() != task.file_links.len() {
            return Err(ApiError::field(
                "file_links",
                "Нет доказанного пути для всех файловых ссылок",
            ));
        }
        for (index, (old, new)) in task.file_links.iter().zip(rebased).enumerate() {
            if old.label != new.label {
                return Err(ApiError::field(
                    "file_links",
                    "Метки файловых ссылок изменились",
                ));
            }
            links.push(LinkProof {
                task: *id,
                index,
                from: old.path.clone(),
                to: new.path.clone(),
            });
        }
        if !rebased.is_empty() {
            value["file_links"] = json!(rebased);
        }
        portable_task(&value)?;
        after.insert(task_key(intent.to, *id), value);
    }
    if before.contains_key(&from_order) {
        after.insert(from_order, json!({"ids": source_order.iter().filter(|id| !member_set.contains(id)).collect::<Vec<_>>()}));
    }
    after.insert(to_order, json!({"ids": target_order.iter().chain(source_order.iter().filter(|id| member_set.contains(id))).collect::<Vec<_>>()}));
    Ok(Plan {
        members,
        scope: scope.into_iter().collect(),
        source_order,
        target_order,
        after,
        links,
    })
}

pub fn compare_tasks(a: &Task, b: &Task) -> std::cmp::Ordering {
    fn status(s: TaskStatus) -> u8 {
        match s {
            TaskStatus::Doing => 0,
            TaskStatus::Todo => 1,
            TaskStatus::Waiting => 2,
            TaskStatus::Done => 3,
            TaskStatus::Canceled => 4,
        }
    }
    fn priority(p: Priority) -> u8 {
        match p {
            Priority::High => 0,
            Priority::Medium => 1,
            Priority::Low => 2,
            Priority::None => 3,
        }
    }
    fn due(t: &Task) -> Option<&str> {
        t.due.as_ref().map(|d| match d {
            Due::Date { date } => date.as_str(),
            Due::Datetime { at, .. } => at.as_str(),
        })
    }
    fn nullable(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
        match (a, b) {
            (Some(a), Some(b)) => a.cmp(b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            _ => std::cmp::Ordering::Equal,
        }
    }
    status(a.status)
        .cmp(&status(b.status))
        .then(nullable(due(a), due(b)))
        .then(priority(a.priority).cmp(&priority(b.priority)))
        .then(nullable(a.planned_on.as_deref(), b.planned_on.as_deref()))
        .then(a.created_at.cmp(&b.created_at))
        .then(a.id.cmp(&b.id))
}
