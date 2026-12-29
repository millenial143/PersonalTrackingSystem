use super::*;
use chrono::{Datelike, Days};
use chrono_tz::Tz;

pub const RECURRENCE_KEY: &str = "pts.recurrence";
pub const RECURRENCE_OCCURRENCE_KEY: &str = "pts.recurrence_occurrence";
const COMPLETION_TIMESTAMP_SAMPLE: &str = "2000-01-01T00:00:00.000Z";

#[derive(Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Recurrence {
    Interval {
        every_days: u16,
        start_on: String,
        timezone: String,
    },
    Weekdays {
        weekdays: Vec<u8>,
        start_on: String,
        timezone: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecurrenceOccurrence {
    pub series_id: Uuid,
    pub scheduled_on: String,
}

impl Task {
    pub fn recurrence_occurrence(&self, id: Uuid, completed_at: &str) -> Result<Self> {
        let scheduled_on = self
            .planned_on
            .clone()
            .ok_or_else(|| rule_error("Укажите плановую дату повтора"))?;
        let mut occurrence = self.clone();
        occurrence.id = id;
        occurrence.source = None;
        occurrence.parent_task_id = None;
        occurrence.revision = 1;
        occurrence.status = TaskStatus::Done;
        occurrence.created_at = Some(completed_at.into());
        occurrence.updated_at = completed_at.into();
        occurrence.completed_at = Some(completed_at.into());
        occurrence.extensions.remove(RECURRENCE_KEY);
        occurrence.extensions.remove(PLANNED_DATES_KEY);
        occurrence.extensions.insert(
            RECURRENCE_OCCURRENCE_KEY.into(),
            serde_json::json!(RecurrenceOccurrence {
                series_id: self.id,
                scheduled_on,
            }),
        );
        Ok(occurrence)
    }

    pub fn validate_recurrence_completion_size(&self) -> Result<()> {
        if self.extensions.contains_key(RECURRENCE_KEY) {
            let projected = self.recurrence_occurrence(self.id, COMPLETION_TIMESTAMP_SAMPLE)?;
            if serde_json::to_vec(&projected).unwrap().len() > TASK_JSON_LIMIT {
                return Err(rule_error(
                    "Запись завершённого повтора превысит 256 KiB. Сократите объём данных задачи",
                ));
            }
        }
        Ok(())
    }
}

fn rule_error(message: &str) -> ApiError {
    ApiError::field("extensions.pts.recurrence", message)
}

impl Recurrence {
    pub fn from_extensions(extensions: &Map<String, Value>) -> Result<Option<Self>> {
        extensions
            .get(RECURRENCE_KEY)
            .map(|value| {
                let rule: Self = serde_json::from_value(value.clone())
                    .map_err(|_| rule_error("Некорректное правило повтора"))?;
                rule.start()?;
                rule.timezone()?;
                match &rule {
                    Self::Interval { every_days, .. } if !(1..=3650).contains(every_days) => {
                        return Err(rule_error("Интервал повтора должен быть от 1 до 3650 дней"));
                    }
                    Self::Weekdays { weekdays, .. }
                        if weekdays.is_empty()
                            || weekdays.iter().any(|d| !(1..=7).contains(d))
                            || weekdays.windows(2).any(|days| days[0] >= days[1]) =>
                    {
                        return Err(rule_error(
                            "Укажите уникальные дни недели от 1 до 7 по порядку",
                        ));
                    }
                    _ => {}
                }
                Ok(rule)
            })
            .transpose()
    }

    pub fn start(&self) -> Result<NaiveDate> {
        let start = match self {
            Self::Interval { start_on, .. } | Self::Weekdays { start_on, .. } => start_on,
        };
        parse_day(start).map_err(|_| rule_error("Ожидается дата начала YYYY-MM-DD"))
    }

    pub fn timezone(&self) -> Result<Tz> {
        let timezone = match self {
            Self::Interval { timezone, .. } | Self::Weekdays { timezone, .. } => timezone,
        };
        timezone
            .parse()
            .map_err(|_| rule_error("Ожидается часовой пояс IANA"))
    }

    pub fn after_occurrence(&self, scheduled_on: &str, completed_at: &str) -> Result<NaiveDate> {
        let scheduled = parse_day(scheduled_on)?;
        let completed = DateTime::parse_from_rfc3339(completed_at)
            .map_err(|_| ApiError::field("completed_at", "Некорректная дата завершения повтора"))?
            .with_timezone(&self.timezone()?)
            .date_naive();
        scheduled
            .max(completed)
            .succ_opt()
            .filter(|day| date(&day.to_string()).is_ok())
            .ok_or_else(|| rule_error("Следующий повтор выходит за диапазон дат"))
    }

    pub fn on_or_after(&self, minimum: NaiveDate) -> Result<NaiveDate> {
        let start = self.start()?;
        let minimum = start.max(minimum);
        let offset = match self {
            Self::Interval { every_days, .. } => {
                let interval = u64::from(*every_days);
                if interval == 0 {
                    return Err(rule_error("Интервал должен быть положительным"));
                }
                let elapsed = minimum.signed_duration_since(start).num_days() as u64;
                (interval - elapsed % interval) % interval
            }
            Self::Weekdays { weekdays, .. } => {
                let weekday = minimum.weekday().num_days_from_monday() as u8;
                let offset = (0..7)
                    .find(|offset| weekdays.contains(&((weekday + offset) % 7 + 1)))
                    .ok_or_else(|| rule_error("Укажите дни недели от 1 до 7"))?;
                u64::from(offset)
            }
        };
        let next = minimum
            .checked_add_days(Days::new(offset))
            .ok_or_else(|| rule_error("Следующий повтор выходит за диапазон дат"))?;
        date(&next.to_string())
            .map_err(|_| rule_error("Следующий повтор выходит за диапазон дат"))?;
        Ok(next)
    }
}

fn parse_day(value: &str) -> Result<NaiveDate> {
    date(value)?;
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map_err(|_| ApiError::field("date", "Некорректная дата YYYY-MM-DD"))
}

pub(crate) fn validate_recurrence(task: &Task) -> Result<bool> {
    let rule = Recurrence::from_extensions(&task.extensions)?;
    let mut generated_occurrence = false;
    if let Some(value) = task.extensions.get(RECURRENCE_OCCURRENCE_KEY) {
        let occurrence: RecurrenceOccurrence =
            serde_json::from_value(value.clone()).map_err(|_| {
                ApiError::field(
                    "extensions.pts.recurrence_occurrence",
                    "Некорректная запись повтора",
                )
            })?;
        if rule.is_some()
            || occurrence.series_id.is_nil()
            || occurrence.series_id == task.id
            || task.status != TaskStatus::Done
            || task.parent_task_id.is_some()
            || task.planned_on.as_deref() != Some(occurrence.scheduled_on.as_str())
        {
            return Err(ApiError::field(
                "extensions.pts.recurrence_occurrence",
                "Некорректная запись повтора",
            ));
        }
        let scheduled = parse_day(&occurrence.scheduled_on)?;
        generated_occurrence = task.source.is_none()
            && value["series_id"] == occurrence.series_id.to_string()
            && scheduled.to_string() == occurrence.scheduled_on;
    }
    if let Some(rule) = rule {
        if task.source.is_some() {
            return Err(rule_error(
                "Календарную задачу нельзя сделать повторяющейся",
            ));
        }
        let planned = task
            .planned_on
            .as_deref()
            .ok_or_else(|| rule_error("Укажите плановую дату повтора"))?;
        let planned = parse_day(planned)?;
        if task.status == TaskStatus::Done || rule.on_or_after(planned)? != planned {
            return Err(rule_error("Некорректная плановая дата или статус серии"));
        }
    }
    if (task.extensions.contains_key(RECURRENCE_KEY)
        || task.extensions.contains_key(RECURRENCE_OCCURRENCE_KEY))
        && let Some(dates) = task.extensions.get("pts.planned_dates")
        && (dates.as_array().is_none_or(|dates| dates.len() != 1)
            || dates[0].as_str() != task.planned_on.as_deref())
    {
        return Err(rule_error("У повтора должна быть одна плановая дата"));
    }
    Ok(generated_occurrence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(value: Value) -> Result<Recurrence> {
        Ok(
            Recurrence::from_extensions(&Map::from_iter([(RECURRENCE_KEY.to_owned(), value)]))?
                .unwrap(),
        )
    }

    #[test]
    fn recurrence_stays_anchored_across_months_leap_days_and_missed_dates() {
        let rule = rule(json!({"kind":"interval","every_days":3,"start_on":"2024-02-26","timezone":"Asia/Yekaterinburg"})).unwrap();
        for (minimum, expected) in [
            ("2024-02-25", "2024-02-26"),
            ("2024-02-27", "2024-02-29"),
            ("2024-03-01", "2024-03-03"),
            ("2024-04-01", "2024-04-02"),
        ] {
            assert_eq!(
                rule.on_or_after(parse_day(minimum).unwrap())
                    .unwrap()
                    .to_string(),
                expected
            );
        }
    }

    #[test]
    fn recurrence_weekdays_use_iso_days_and_validate_rules() {
        let rule_value = json!({"kind":"weekdays","weekdays":[1,5],"start_on":"2026-01-03","timezone":"Asia/Yekaterinburg"});
        let schedule = rule(rule_value.clone()).unwrap();
        assert_eq!(
            schedule
                .on_or_after(schedule.start().unwrap())
                .unwrap()
                .to_string(),
            "2026-01-05"
        );
        assert_eq!(
            schedule
                .on_or_after(parse_day("2026-01-06").unwrap())
                .unwrap()
                .to_string(),
            "2026-01-09"
        );
        let crossing = DateTime::parse_from_rfc3339("2026-01-04T20:00:00Z").unwrap();
        assert_eq!(
            crossing
                .with_timezone(&schedule.timezone().unwrap())
                .date_naive()
                .to_string(),
            "2026-01-05"
        );
        for (field, invalid) in [
            ("weekdays", json!([])),
            ("weekdays", json!([5, 1])),
            ("weekdays", json!([1, 1])),
            ("weekdays", json!([0, 8])),
            ("timezone", json!("GMT+5")),
            ("start_on", json!("2026-02-29")),
            ("every_days", json!(1)),
        ] {
            let mut value = rule_value.clone();
            value[field] = invalid;
            assert!(rule(value).is_err());
        }
        for every_days in [0, 3651] {
            assert!(rule(json!({"kind":"interval","every_days":every_days,"start_on":"2026-01-03","timezone":"UTC"})).is_err());
        }
    }
}
