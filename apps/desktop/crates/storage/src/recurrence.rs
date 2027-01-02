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
#[path = "../../../../../tests/rust/storage/unit/recurrence_budget_tests.rs"]
mod budget_tests;

#[cfg(test)]
#[path = "../../../../../tests/rust/storage/unit/recurrence_tests.rs"]
mod tests;
