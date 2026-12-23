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
            let minimum = match self.latest_recurrence_completion(task.project_id, task.id)? {
                Some(completed) => {
                    today.max(tomorrow(completed.with_timezone(&zone).date_naive())?)
                }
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
        let next = rule.on_or_after(tomorrow(today)?)?;
        task.updated_at = instant.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut occurrence = task.clone();
        occurrence.id = Uuid::new_v4();
        occurrence.source = None;
        occurrence.parent_task_id = None;
        occurrence.revision = 1;
        occurrence.status = TaskStatus::Done;
        occurrence.created_at = task.updated_at.clone();
        occurrence.completed_at = Some(task.updated_at.clone());
        occurrence.extensions.remove(RECURRENCE_KEY);
        occurrence.extensions.remove(PLANNED_DATES_KEY);
        occurrence.extensions.insert(
            RECURRENCE_OCCURRENCE_KEY.into(),
            json!(RecurrenceOccurrence {
                series_id: task.id,
                scheduled_on: planned.to_owned()
            }),
        );

        task.set_recurrence_plan(next);
        task.outcome.clear();
        for item in &mut task.checklist {
            item.done = false;
        }
        Ok(Some(occurrence))
    }

    fn latest_recurrence_completion(
        &self,
        project: Uuid,
        series: Uuid,
    ) -> Result<Option<DateTime<Utc>>> {
        let completion: Option<String> = self.conn.query_row(
            r#"SELECT json_extract(json,'$.completed_at') FROM tasks
               WHERE project_id=?1 AND json_extract(json,'$.extensions."pts.recurrence_occurrence".series_id')=?2
               ORDER BY julianday(json_extract(json,'$.completed_at')) DESC LIMIT 1"#,
            params![project.to_string(), series.to_string()],
            |row| row.get(0),
        ).optional().map_err(sql)?;
        completion
            .map(|value| {
                DateTime::parse_from_rfc3339(&value)
                    .map(|time| time.with_timezone(&Utc))
                    .map_err(|_| {
                        ApiError::field("completed_at", "Некорректная дата завершения повтора")
                    })
            })
            .transpose()
    }
}

fn tomorrow(day: NaiveDate) -> Result<NaiveDate> {
    day.succ_opt()
        .ok_or_else(|| ApiError::field("planned_on", "Следующий повтор выходит за диапазон дат"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
