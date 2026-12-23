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
impl SqlStore<'_> {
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
            ids = self.project_ids()?;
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
            match self.all_tasks(id) {
                Ok(items) => {
                    tasks.extend(items);
                    diagnostics.extend(self.project(id)?.diagnostics);
                }
                Err(error) => {
                    if input.project_id == Some(id) {
                        return Err(error);
                    }
                    diagnostics.push(Diagnostic {
                        path: id.to_string(),
                        code: error.code,
                        message: error.message,
                    });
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
        let active_list_time = (manual_order && !input.include_done).then(Utc::now);
        tasks.retain(|v| {
            let t = &v.task;
            if let Some(instant) = active_list_time
                && let Ok(Some(rule)) = Recurrence::from_extensions(&t.extensions)
                && let Ok(timezone) = rule.timezone()
                && let Some(planned) = t.planned_on.as_deref().and_then(|date| day(date).ok())
                && planned > instant.with_timezone(&timezone).date_naive()
            {
                return false;
            }
            let due = due_day(t, zone).map(|d| d.to_string());
            (input.include_done || !t.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY))
                && (input.include_deleted || t.deleted_at.is_none())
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
                    .is_none_or(|yes| yes == (!task_planned_dates(t).is_empty() || t.due.is_some()))
                && ((input.planned_from.is_none() && input.planned_to.is_none())
                    || task_planned_dates(t).iter().any(|planned| {
                        range(
                            Some(planned),
                            input.planned_from.as_deref(),
                            input.planned_to.as_deref(),
                        )
                    }))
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
        let archived = self
            .project_ids()?
            .into_iter()
            .filter(|id| {
                self.project(*id)
                    .ok()
                    .and_then(|v| v.project)
                    .is_some_and(|p| p.archived_at.is_some())
            })
            .collect::<Vec<_>>();
        let section = |t: &Task| -> Option<String> {
            if t.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY) {
                return None;
            }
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
            let recurrence = Recurrence::from_extensions(&t.extensions).ok().flatten();
            let recurrence_plan = recurrence.as_ref().and_then(|rule| {
                let window_day = if input.date.is_some() {
                    today
                } else {
                    instant.with_timezone(&rule.timezone().ok()?).date_naive()
                };
                Some((day(t.planned_on.as_deref()?).ok()?, window_day))
            });
            if let Some((planned, current)) = recurrence_plan
                && input.view != "upcoming"
                && planned > current
            {
                return None;
            }
            if input.view == "all" {
                return Some("all".into());
            }
            // Deferred tasks remain discoverable in All and task reads, but do
            // not consume slots or counts in actionable date-based dashboards.
            if task_extension_flag(&t.extensions, "inactive") == Some(true)
                || t.extensions.get("pts.idea").and_then(Value::as_bool) == Some(true)
            {
                return None;
            }
            let due = due_day(t, zone);
            let planned = task_planned_dates(t)
                .into_iter()
                .filter_map(|s| day(s).ok())
                .collect::<Vec<_>>();
            if input.view == "upcoming" {
                if let Some((planned, current)) = recurrence_plan
                    && planned > current
                {
                    return (planned.signed_duration_since(current) <= Days::days(30))
                        .then(|| planned.to_string());
                }
                return due
                    .into_iter()
                    .chain(planned.iter().copied())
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
            } else if if let Some((planned, current)) = recurrence_plan {
                planned <= current
            } else if t.extensions.contains_key(PLANNED_DATES_KEY) {
                planned.contains(&today)
            } else {
                planned.iter().any(|d| *d <= today)
            } {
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
#[path = "sqlite_dashboard_tests.rs"]
mod dashboard_tests;

#[cfg(test)]
#[path = "inactive_dashboard_tests.rs"]
mod inactive_dashboard_tests;
