use super::*;
use chrono::{DateTime, Duration as Days, NaiveDate, Utc};
use unicode_casefold::UnicodeCaseFold;

pub(super) fn compare_tasks(a: &TaskView, b: &TaskView) -> std::cmp::Ordering {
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
    status(a.task.status)
        .cmp(&status(b.task.status))
        .then(nullable(due(&a.task), due(&b.task)))
        .then(priority(a.task.priority).cmp(&priority(b.task.priority)))
        .then(nullable(
            a.task.planned_on.as_deref(),
            b.task.planned_on.as_deref(),
        ))
        .then(a.task.created_at.cmp(&b.task.created_at))
        .then(a.task.id.cmp(&b.task.id))
}
fn day(value: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| ApiError::field("date", "Ожидается дата YYYY-MM-DD"))
}
fn due_day(task: &Task, zone: chrono_tz::Tz) -> Option<NaiveDate> {
    match &task.due {
        Some(Due::Date { date }) => day(date).ok(),
        Some(Due::Datetime { at, .. }) => DateTime::parse_from_rfc3339(at)
            .ok()
            .map(|d| d.with_timezone(&zone).date_naive()),
        None => None,
    }
}
fn compare_dashboard_tasks(a: &TaskView, b: &TaskView, zone: chrono_tz::Tz) -> std::cmp::Ordering {
    // Calendar dates retain their local day; timestamps compare by their actual
    // instant, not RFC3339 text (whose offsets need not be equal).
    let deadline = |task: &Task| {
        due_day(task, zone).map(|day| {
            let instant = match &task.due {
                Some(Due::Datetime { at, .. }) => DateTime::parse_from_rfc3339(at)
                    .ok()
                    .map(|at| at.with_timezone(&Utc)),
                _ => None,
            };
            (day, instant)
        })
    };
    let deadline_order = match (deadline(&a.task), deadline(&b.task)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    };
    deadline_order.then_with(|| {
        let mut a = a.clone();
        let mut b = b.clone();
        a.task.status = TaskStatus::Todo;
        b.task.status = TaskStatus::Todo;
        a.task.due = None;
        b.task.due = None;
        compare_tasks(&a, &b)
    })
}
fn paged(
    tasks: Vec<TaskView>,
    diagnostics: Vec<Diagnostic>,
    filter: &Value,
    cursor: Option<&str>,
    limit: Option<usize>,
    order_etag: Option<String>,
) -> Result<TasksList> {
    let limit = limit.unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(ApiError::field("limit", "Допустимый limit: 1..500"));
    }
    let generation = hash(
        &serde_json::to_vec(&(
            tasks
                .iter()
                .map(|t| (&t.task.id, &t.etag))
                .collect::<Vec<_>>(),
            &diagnostics,
            filter,
            limit,
            &order_etag,
        ))
        .unwrap(),
    );
    let offset = if let Some(c) = cursor {
        let (g, o) = c
            .split_once(':')
            .ok_or_else(|| ApiError::new(ErrorCode::CursorExpired, "Недействительный cursor"))?;
        if g != generation {
            return Err(ApiError::new(
                ErrorCode::CursorExpired,
                "Список изменился, начните чтение сначала",
            ));
        }
        o.parse::<usize>()
            .map_err(|_| ApiError::new(ErrorCode::CursorExpired, "Недействительный cursor"))?
    } else {
        0
    };
    if offset > tasks.len() {
        return Err(ApiError::new(
            ErrorCode::CursorExpired,
            "Недействительный cursor",
        ));
    }
    let mut page = vec![];
    let mut size = 0;
    for task in tasks.iter().skip(offset).take(limit) {
        let n = serde_json::to_vec(task).unwrap().len();
        if !page.is_empty() && size + n > 700000 {
            break;
        }
        size += n;
        page.push(task.clone());
    }
    let end = offset + page.len();
    Ok(TasksList {
        tasks: page,
        diagnostics,
        next_cursor: (end < tasks.len()).then(|| format!("{generation}:{end}")),
        order_etag,
    })
}
impl Store {
    pub(super) fn validate_links(&self, task: &Task) -> Result<()> {
        let root = PathBuf::from(self.entry(task.project_id)?.canonical_path);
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
    pub(super) fn checked_write(&self, id: Uuid) -> Result<PathBuf> {
        let (_, project, dir) = self.checked_project(id)?;
        if project.archived_at.is_some() || !writable(&dir) {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "Проект доступен только для чтения",
            ));
        }
        Ok(dir)
    }
    pub(super) fn mutate(&self, input: MutateTask, deleted: bool) -> Result<Value> {
        let dir = self.checked_write(input.project_id)?;
        let _guard = project_lock(&dir)?;
        let method = if deleted {
            "tasks.delete"
        } else {
            "tasks.restore"
        };
        self.transact(method, json!(input), input.request_id, || {
            let current = self.task_at(&dir, input.task_id, input.project_id)?;
            if current.etag != input.expected_etag {
                let mut e = ApiError::new(
                    ErrorCode::Conflict,
                    "Задача изменена. Прочитайте актуальную версию",
                );
                e.current = Some(json!(current));
                return Err(e);
            }
            let mut task = current.task;
            task.deleted_at = if deleted { Some(now()) } else { None };
            task.revision = task
                .revision
                .checked_add(1)
                .ok_or_else(|| ApiError::field("revision", "Исчерпан счётчик revision"))?;
            task.updated_at = now();
            task.validate()?;
            let data = bytes(&task)?;
            let view = TaskView {
                task,
                etag: hash(&data),
                availability: Availability::Available,
                committed: true,
                index_pending: false,
            };
            Ok((
                Target::Task {
                    project_id: input.project_id,
                    task_id: input.task_id,
                },
                Some(current.etag),
                data,
                json!(view),
            ))
        })
    }
    pub(super) fn copy_task(&self, input: CopyTask) -> Result<Value> {
        let (_, _, source) = self.checked_project(input.project_id)?;
        let target = self.checked_write(input.target_project_id)?;
        let mut dirs = vec![
            (input.project_id, source.clone()),
            (input.target_project_id, target),
        ];
        dirs.sort_by_key(|v| v.0);
        dirs.dedup_by_key(|v| v.0);
        // Read-only source projects need no new runtime files; the service serializes its own writes.
        let _guards = dirs
            .iter()
            .filter(|(_, d)| writable(d))
            .map(|(_, d)| project_lock(d))
            .collect::<Result<Vec<_>>>()?;
        self.transact("tasks.copy", json!(input), input.request_id, || {
            let current = self.task_at(&source, input.task_id, input.project_id)?;
            if current.etag != input.expected_etag {
                let mut e = ApiError::new(ErrorCode::Conflict, "Исходная задача изменена");
                e.current = Some(json!(current));
                return Err(e);
            }
            let mut task = current.task;
            task.id = Uuid::new_v4();
            task.project_id = input.target_project_id;
            task.parent_task_id = None;
            task.source = None;
            task.deleted_at = None;
            task.status = TaskStatus::Todo;
            task.completed_at = None;
            task.updated_at = now();
            task.created_at = Some(task.updated_at.clone());
            task.revision = 1;
            // Relative file links refer to the source folder and cannot silently point elsewhere.
            if input.project_id != input.target_project_id {
                task.file_links.clear();
            }
            for item in &mut task.checklist {
                item.id = Uuid::new_v4();
                item.done = false;
            }
            task.validate()?;
            let data = bytes(&task)?;
            let view = TaskView {
                task: task.clone(),
                etag: hash(&data),
                availability: Availability::Available,
                committed: true,
                index_pending: false,
            };
            Ok((
                Target::Task {
                    project_id: task.project_id,
                    task_id: task.id,
                },
                None,
                data,
                json!(view),
            ))
        })
    }
    fn collect(
        &self,
        input: &ListTasks,
        zone: chrono_tz::Tz,
        manual_order: bool,
    ) -> Result<(Vec<TaskView>, Vec<Diagnostic>, Option<String>)> {
        for date in [
            &input.planned_from,
            &input.planned_to,
            &input.due_from,
            &input.due_to,
        ]
        .into_iter()
        .flatten()
        {
            day(date)?;
        }
        if input
            .planned_from
            .as_ref()
            .zip(input.planned_to.as_ref())
            .is_some_and(|(a, b)| a > b)
            || input
                .due_from
                .as_ref()
                .zip(input.due_to.as_ref())
                .is_some_and(|(a, b)| a > b)
        {
            return Err(ApiError::field("date", "Начало диапазона позже конца"));
        }
        let mut ids = input.project_ids.clone();
        if let Some(id) = input.project_id {
            ids.push(id);
        }
        if ids.is_empty() {
            ids = self
                .registry()?
                .0
                .projects
                .iter()
                .map(|p| p.project_id)
                .collect();
        }
        ids.sort();
        ids.dedup();
        let single_project = (manual_order
            && ids.len() == 1
            && (input.project_id.is_some() || !input.project_ids.is_empty()))
        .then(|| ids[0]);
        let mut tasks = vec![];
        let mut diagnostics = vec![];
        for id in ids {
            let mut cursor = None;
            loop {
                let query: ListTasks = decode(
                    json!({"project_id":id,"include_done":true,"include_deleted":true,"limit":500,"cursor":cursor}),
                )?;
                match self.list_page(query) {
                    Ok(v) => {
                        let page: TasksList = decode(v)?;
                        tasks.extend(page.tasks);
                        if cursor.is_none() {
                            diagnostics.extend(page.diagnostics);
                        }
                        cursor = page.next_cursor;
                        if cursor.is_none() {
                            break;
                        }
                    }
                    Err(e) => {
                        if input.project_id == Some(id) {
                            return Err(e);
                        }
                        diagnostics.push(Diagnostic {
                            path: id.to_string(),
                            code: e.code,
                            message: e.message,
                        });
                        break;
                    }
                }
            }
        }
        tasks.sort_by(compare_tasks);
        let order_etag = if let Some(project_id) = single_project {
            self.order_project_list(project_id, &mut tasks, &mut diagnostics)?
        } else {
            None
        };
        let fold = |s: &str| s.case_fold().collect::<String>();
        let query = input.query.as_deref().map(fold);
        let wanted_tags = input.tags.iter().map(|s| fold(s)).collect::<Vec<_>>();
        tasks.retain(|v| {
            let t = &v.task;
            let due = due_day(t, zone).map(|d| d.to_string());
            (input.include_deleted || t.deleted_at.is_none())
                && (input.include_done
                    || !input.statuses.is_empty()
                    || !matches!(t.status, TaskStatus::Done | TaskStatus::Canceled))
                && (input.statuses.is_empty() || input.statuses.contains(&t.status))
                && (input.priorities.is_empty() || input.priorities.contains(&t.priority))
                && (wanted_tags.is_empty() || t.tags.iter().any(|s| wanted_tags.contains(&fold(s))))
                && query
                    .as_ref()
                    .is_none_or(|q| fold(&t.title).contains(q) || fold(&t.description).contains(q))
                && input
                    .has_dates
                    .is_none_or(|yes| yes == (t.planned_on.is_some() || t.due.is_some()))
                && range(
                    t.planned_on.as_deref(),
                    input.planned_from.as_deref(),
                    input.planned_to.as_deref(),
                )
                && range(
                    due.as_deref(),
                    input.due_from.as_deref(),
                    input.due_to.as_deref(),
                )
        });
        diagnostics.truncate(200);
        Ok((tasks, diagnostics, order_etag))
    }
    pub(super) fn list(&self, mut input: ListTasks) -> Result<Value> {
        let (tasks, diagnostics, order_etag) = self.collect(&input, local_zone()?, true)?;
        let cursor = input.cursor.take();
        Ok(json!(paged(
            tasks,
            diagnostics,
            &json!(input),
            cursor.as_deref(),
            input.limit,
            order_etag,
        )?))
    }
    pub(super) fn dashboard(&self, input: DashboardQuery) -> Result<Value> {
        self.dashboard_at(input, Utc::now())
    }
    fn dashboard_at(&self, mut input: DashboardQuery, instant: DateTime<Utc>) -> Result<Value> {
        if input.timezone.is_empty() {
            input.timezone = iana_time_zone::get_timezone()
                .map_err(|_| ApiError::field("timezone", "Укажите timezone"))?;
        }
        let zone = input
            .timezone
            .parse::<chrono_tz::Tz>()
            .map_err(|_| ApiError::field("timezone", "Некорректная timezone"))?;
        let today = match &input.date {
            Some(d) => day(d)?,
            None => instant.with_timezone(&zone).date_naive(),
        };
        if !matches!(input.view.as_str(), "today" | "upcoming" | "all" | "trash") {
            return Err(ApiError::field(
                "view",
                "Допустимые виды: today, upcoming, all, trash",
            ));
        }
        let mut filters = input.filters.clone().unwrap_or(decode(json!({}))?);
        let mut nested = filters.project_ids.clone();
        if let Some(id) = filters.project_id {
            nested.push(id);
        }
        nested.sort();
        nested.dedup();
        filters.project_ids = if nested.is_empty() {
            input.project_ids.clone()
        } else if input.project_ids.is_empty() {
            nested
        } else {
            nested
                .into_iter()
                .filter(|id| input.project_ids.contains(id))
                .collect()
        };
        filters.project_id = None;
        let empty_selection = !input.project_ids.is_empty() && filters.project_ids.is_empty();
        filters.include_deleted = input.view == "trash";
        filters.include_done =
            input.view == "trash" || (input.view == "all" && filters.include_done);
        let (tasks, diagnostics, _) = if empty_selection {
            (vec![], vec![], None)
        } else {
            self.collect(&filters, zone, false)?
        };
        let registry = self.registry()?.0;
        let archived = registry
            .projects
            .iter()
            .filter_map(|p| {
                self.project_view(p)
                    .project
                    .filter(|p| p.archived_at.is_some())
                    .map(|p| p.id)
            })
            .collect::<Vec<_>>();
        let section = |t: &Task| -> Option<String> {
            if input.view == "trash" {
                return t.deleted_at.is_some().then(|| "trash".into());
            }
            if t.deleted_at.is_some()
                || (archived.contains(&t.project_id)
                    && !(input.view == "all" && input.include_archived))
                || (input.view != "all"
                    && matches!(t.status, TaskStatus::Done | TaskStatus::Canceled))
            {
                return None;
            }
            if input.view == "all" {
                return Some("all".into());
            }
            let due = due_day(t, zone);
            let planned = t.planned_on.as_deref().and_then(|s| day(s).ok());
            if input.view == "upcoming" {
                return [due, planned]
                    .into_iter()
                    .flatten()
                    .filter(|d| *d > today && d.signed_duration_since(today) <= Days::days(30))
                    .min()
                    .map(|d| d.to_string());
            }
            let overdue = match &t.due {
                Some(Due::Datetime { at, .. }) if input.date.is_none() => {
                    DateTime::parse_from_rfc3339(at).is_ok_and(|at| at < instant)
                }
                _ => due.is_some_and(|d| d < today),
            };
            if overdue {
                Some("overdue".into())
            } else if due == Some(today) {
                Some("due_today".into())
            } else if planned.is_some_and(|d| d <= today) {
                Some("planned".into())
            } else if t.status == TaskStatus::Doing {
                Some("doing".into())
            } else {
                None
            }
        };
        let mut selected = tasks
            .into_iter()
            .filter(|v| section(&v.task).is_some())
            .collect::<Vec<_>>();
        let section_rank = |k: &str| {
            match k {
                "overdue" => "0",
                "due_today" => "1",
                "planned" => "2",
                "doing" => "3",
                _ => k,
            }
            .to_owned()
        };
        selected.sort_by(|a, b| {
            section_rank(&section(&a.task).unwrap())
                .cmp(&section_rank(&section(&b.task).unwrap()))
                .then_with(|| compare_dashboard_tasks(a, b, zone))
        });
        let total = selected.len();
        let mut counts = std::collections::BTreeMap::new();
        for t in &selected {
            *counts.entry(section(&t.task).unwrap()).or_insert(0usize) += 1;
        }
        let cursor = input.cursor.take();
        // A deadline can cross "now" without changing a file or the row order.
        // Expire older pages if their section assignments no longer agree.
        let snapshot = json!((
            &input,
            today,
            selected
                .iter()
                .map(|view| section(&view.task))
                .collect::<Vec<_>>()
        ));
        let page = paged(
            selected,
            diagnostics,
            &snapshot,
            cursor.as_deref(),
            input.limit,
            None,
        )?;
        let mut sections: Vec<DashboardSection> = vec![];
        for task in page.tasks {
            let key = section(&task.task).unwrap();
            if let Some(s) = sections.iter_mut().find(|s| s.key == key) {
                s.tasks.push(task);
            } else {
                sections.push(DashboardSection {
                    count: counts[&key],
                    key,
                    tasks: vec![task],
                });
            }
        }
        Ok(json!(Dashboard {
            sections,
            total,
            partial: !page.diagnostics.is_empty(),
            diagnostics: page.diagnostics,
            next_cursor: page.next_cursor
        }))
    }
}
fn range(value: Option<&str>, from: Option<&str>, to: Option<&str>) -> bool {
    (from.is_none() && to.is_none())
        || value.is_some_and(|v| from.is_none_or(|f| v >= f) && to.is_none_or(|t| v <= t))
}

fn local_zone() -> Result<chrono_tz::Tz> {
    iana_time_zone::get_timezone()
        .map_err(|_| ApiError::field("timezone", "Не удалось определить локальный часовой пояс"))?
        .parse()
        .map_err(|_| ApiError::field("timezone", "Некорректный локальный часовой пояс"))
}

#[cfg(test)]
#[path = "dashboard_tests.rs"]
mod dashboard_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn create(store: &Store, id: &Value, title: &str, extra: Value) -> Value {
        let mut p = json!({"project_id":id,"request_id":Uuid::new_v4(),"title":title});
        p.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        store.request("tasks.create", p).unwrap()
    }
    #[test]
    fn nullable_patch_filters_trash_and_copy_are_real_file_operations() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let id = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
        let task = create(
            &store,
            &id,
            "СТРОКА Straße",
            json!({"planned_on":"2026-12-01","due":{"kind":"date","date":"2026-12-02"}}),
        );
        let updated=store.request("tasks.update",json!({"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":Uuid::new_v4(),"patch":{"status":"done","outcome":"Проверено","due":null}})).unwrap();
        assert!(updated["task"]["due"].is_null());
        assert_eq!(updated["task"]["planned_on"], "2026-12-01");
        let list = store
            .request(
                "tasks.list",
                json!({"project_id":id,"statuses":["done"],"query":"strasse"}),
            )
            .unwrap();
        assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
        let copied=store.request("tasks.copy",json!({"project_id":id,"target_project_id":id,"task_id":updated["task"]["id"],"expected_etag":updated["etag"],"request_id":Uuid::new_v4()})).unwrap();
        assert_ne!(copied["task"]["id"], updated["task"]["id"]);
        assert_eq!(copied["task"]["status"], "todo");
        let deleted=store.request("tasks.delete",json!({"project_id":id,"task_id":copied["task"]["id"],"expected_etag":copied["etag"],"request_id":Uuid::new_v4()})).unwrap();
        assert!(deleted["task"]["deleted_at"].is_string());
        let trash = store
            .request("dashboard.get", json!({"view":"trash","project_ids":[id]}))
            .unwrap();
        assert_eq!(trash["total"], 1);
    }
    #[test]
    fn dashboard_intersects_nested_scope_and_uses_requested_timezone_for_date_filters() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let a = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
        let folder = tempfile::tempdir().unwrap();
        let b = store
            .request(
                "projects.connect",
                json!({"request_id":Uuid::new_v4(),"path":folder.path()}),
            )
            .unwrap()["project_id"]
            .clone();
        create(
            &store,
            &a,
            "Today",
            json!({"due":{"kind":"datetime","at":"2026-11-30T20:30:00Z","timezone":"Asia/Yekaterinburg"}}),
        );
        create(&store, &b, "Other", json!({"planned_on":"2026-12-01"}));
        let dashboard=store.request("dashboard.get",json!({"project_ids":[a,b],"date":"2026-12-01","timezone":"Asia/Yekaterinburg","filters":{"project_id":a,"due_from":"2026-12-01","due_to":"2026-12-01"}})).unwrap();
        assert_eq!(dashboard["total"], 1);
        assert_eq!(dashboard["sections"][0]["key"], "due_today");
        assert_eq!(
            dashboard["sections"][0]["tasks"][0]["task"]["title"],
            "Today"
        );
    }
    #[test]
    fn changing_status_does_not_require_existing_links_to_still_exist() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let id = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
        let file = root.path().join("personal/linked.txt");
        fs::write(&file, b"x").unwrap();
        let task = create(
            &store,
            &id,
            "Linked",
            json!({"file_links":[{"path":"linked.txt","label":"file"}]}),
        );
        fs::remove_file(&file).unwrap();
        let updated=store.request("tasks.update",json!({"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":Uuid::new_v4(),"patch":{"status":"done","outcome":"Проверено"}}));
        assert!(updated.is_ok());
    }
}
