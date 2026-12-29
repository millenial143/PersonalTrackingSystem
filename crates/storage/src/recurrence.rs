use super::*;
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};

impl SqlStore<'_> {
    pub(super) fn apply_task_patch(
        &self,
        task: &mut Task,
        mut patch: TaskPatch,
        instant: DateTime<Utc>,
    ) -> Result<Option<Task>> {
        if task.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY) {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "Запись повтора доступна только для чтения",
            ));
        }

        let extensions = patch.extensions.as_ref().unwrap_or(&task.extensions);
        if extensions.contains_key(RECURRENCE_OCCURRENCE_KEY) {
            return Err(ApiError::field(
                "extensions.pts.recurrence_occurrence",
                "Запись создаётся при завершении повтора",
            ));
        }
        let Some(rule) = Recurrence::from_extensions(extensions)? else {
            task.apply(patch)?;
            return Ok(None);
        };
        if extensions
            .get(PLANNED_DATES_KEY)
            .is_some_and(|dates| dates.as_array().is_none_or(|dates| dates.len() > 1))
        {
            return Err(ApiError::field(
                "planned_on",
                "У повтора должна быть одна плановая дата",
            ));
        }

        let zone = rule.timezone()?;
        let today = instant.with_timezone(&zone).date_naive();
        let old_rule = Recurrence::from_extensions(&task.extensions)?;
        if old_rule.as_ref() != Some(&rule) {
            let after_history =
                self.recurrence_history_lower_bound(task.project_id, task.id, &rule)?;
            let minimum = match after_history {
                Some(day) => today.max(day),
                None if old_rule.is_some() => today,
                None => rule.start()?,
            };
            let planned = rule.on_or_after(minimum)?.to_string();
            if let Some(dates) = patch
                .extensions
                .as_mut()
                .and_then(|values| values.get_mut(PLANNED_DATES_KEY))
            {
                *dates = json!([planned]);
            }
            patch.planned_on = Some(Some(planned));
        }

        let completing = patch.status == Some(TaskStatus::Done);
        if completing {
            patch.status = Some(TaskStatus::Todo);
        }
        let unchanged_plan = old_rule.as_ref() == Some(&rule);
        let previous_plan = task.planned_on.clone();
        task.apply(patch)?;
        if unchanged_plan && task.planned_on != previous_plan {
            return Err(ApiError::field(
                "planned_on",
                "Измените правило повтора для смены даты",
            ));
        }
        if !completing {
            return Ok(None);
        }

        let planned = task.planned_on.as_deref().unwrap_or_default();
        if planned > today.to_string().as_str() {
            return Err(ApiError::field(
                "status",
                "Повтор можно завершить с его плановой даты",
            ));
        }
        let completed_at = instant.to_rfc3339_opts(SecondsFormat::Millis, true);
        let next = rule.on_or_after(rule.after_occurrence(planned, &completed_at)?)?;
        task.updated_at = completed_at;
        let occurrence = task.recurrence_occurrence(Uuid::new_v4(), &task.updated_at)?;

        task.set_recurrence_plan(next);
        task.outcome.clear();
        for item in &mut task.checklist {
            item.done = false;
        }
        Ok(Some(occurrence))
    }

    fn recurrence_history_lower_bound(
        &self,
        project: Uuid,
        series: Uuid,
        rule: &Recurrence,
    ) -> Result<Option<NaiveDate>> {
        let mut statement = self
            .conn
            .prepare(
                r#"SELECT json_extract(json,'$.extensions."pts.recurrence_occurrence"'),
                      json_extract(json,'$.completed_at')
               FROM tasks WHERE project_id=?1
                 AND json_type(json,'$.extensions."pts.recurrence_occurrence"')='object'"#,
            )
            .map_err(sql)?;
        let mut rows = statement.query([project.to_string()]).map_err(sql)?;
        let mut lower_bound = None;
        while let Some(row) = rows.next().map_err(sql)? {
            let marker: RecurrenceOccurrence =
                parse(row.get::<_, String>(0).map_err(sql)?.as_str())?;
            if marker.series_id == series {
                let completed_at: String = row.get(1).map_err(sql)?;
                let after_occurrence =
                    rule.after_occurrence(&marker.scheduled_on, &completed_at)?;
                lower_bound = lower_bound.max(Some(after_occurrence));
            }
        }
        Ok(lower_bound)
    }
}

#[cfg(test)]
#[path = "recurrence_budget_tests.rs"]
mod budget_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_timezone_keeps_the_next_plan_after_each_retained_occurrence() {
        let dir = tempfile::tempdir().unwrap();
        let api = Store::new(dir.path()).unwrap();
        let project: Uuid =
            decode(api.request("projects.list", json!({})).unwrap()["personal_project_id"].clone())
                .unwrap();
        let (conn, _) = database::selected(dir.path()).unwrap();
        let store = SqlStore { conn: &conn };
        let mut task = Task::from_create(
            decode(json!({
                "project_id": project,
                "title": "Повтор",
                "request_id": Uuid::new_v4(),
                "extensions": {
                    (RECURRENCE_KEY): {
                        "kind": "interval", "every_days": 1, "start_on": "2024-01-03", "timezone": "UTC"
                    },
                    "custom": {"retained": true}
                }
            })).unwrap(),
            Uuid::new_v4(),
        ).unwrap();
        let instant = |value| {
            DateTime::parse_from_rfc3339(value)
                .unwrap()
                .with_timezone(&Utc)
        };
        let done = || decode(json!({"status": "done"})).unwrap();
        let first = store
            .apply_task_patch(&mut task, done(), instant("2024-01-03T00:01:00Z"))
            .unwrap()
            .unwrap();
        assert_eq!(first.planned_on.as_deref(), Some("2024-01-03"));

        let mut earlier_plan = task.clone();
        earlier_plan.planned_on = Some("2024-01-02".into());
        let latest_completion = earlier_plan
            .recurrence_occurrence(Uuid::new_v4(), "2024-01-03T00:01:30.000Z")
            .unwrap();
        let history = [first, latest_completion].map(|run| store.save_task(run).unwrap());

        let mut extensions = task.extensions.clone();
        extensions[RECURRENCE_KEY]["timezone"] = json!("America/Los_Angeles");
        let edit = decode(json!({"extensions": extensions})).unwrap();
        assert!(
            store
                .apply_task_patch(&mut task, edit, instant("2024-01-03T00:02:00Z"))
                .unwrap()
                .is_none()
        );
        assert_eq!(task.planned_on.as_deref(), Some("2024-01-04"));

        let next = store
            .apply_task_patch(&mut task, done(), instant("2024-01-04T08:01:00Z"))
            .unwrap()
            .unwrap();
        assert_eq!(next.planned_on.as_deref(), Some("2024-01-04"));
        assert_eq!(task.planned_on.as_deref(), Some("2024-01-05"));
        for saved in history {
            let id = decode(saved["task"]["id"].clone()).unwrap();
            let retained = store.task(project, id).unwrap();
            assert_eq!(json!(retained.task), saved["task"]);
        }
    }

    #[test]
    fn recurring_completions_use_local_calendar_and_keep_each_snapshot() {
        let conn = Connection::open_in_memory().unwrap();
        let store = SqlStore { conn: &conn };
        let mut task = Task::from_create(
            decode(json!({
                "project_id":Uuid::new_v4(),"title":"Повтор","request_id":Uuid::new_v4(),
                "extensions":{"pts.recurrence":{"kind":"interval","every_days":1,"start_on":"2024-02-28","timezone":"Asia/Yekaterinburg"}}
            })).unwrap(),
            Uuid::new_v4(),
        ).unwrap();
        let patch = || decode(json!({"status":"done"})).unwrap();
        let instant = |value| {
            DateTime::parse_from_rfc3339(value)
                .unwrap()
                .with_timezone(&Utc)
        };
        let first = store
            .apply_task_patch(&mut task, patch(), instant("2024-02-29T20:00:00Z"))
            .unwrap()
            .unwrap();
        assert_eq!(first.planned_on.as_deref(), Some("2024-02-28"));
        assert_eq!(
            first.completed_at.as_deref(),
            Some("2024-02-29T20:00:00.000Z")
        );
        assert_eq!(task.planned_on.as_deref(), Some("2024-03-02"));
        let second = store
            .apply_task_patch(&mut task, patch(), instant("2024-03-01T20:00:00Z"))
            .unwrap()
            .unwrap();
        assert_eq!(second.planned_on.as_deref(), Some("2024-03-02"));
        assert_eq!(task.planned_on.as_deref(), Some("2024-03-03"));
        assert_ne!(first.id, second.id);
        for snapshot in [first, second] {
            snapshot.validate().unwrap();
            assert_eq!(
                snapshot.extensions[RECURRENCE_OCCURRENCE_KEY]["series_id"],
                json!(task.id)
            );
        }
    }
}
