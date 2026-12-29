use super::{Change, DEPENDENT_RECORDS, Record, dependency_conflict, refused_change};
use chrono::NaiveDate;
use pts_domain::{RECURRENCE_KEY, RECURRENCE_OCCURRENCE_KEY, Recurrence};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

pub(super) fn occurrence(id: &str, value: &Value) -> Option<(String, NaiveDate)> {
    let (project, _) = id.split_once('/')?;
    let marker = &value["extensions"][RECURRENCE_OCCURRENCE_KEY];
    let project = Uuid::parse_str(project).ok()?;
    let series = Uuid::parse_str(marker["series_id"].as_str()?).ok()?;
    let day = NaiveDate::parse_from_str(marker["scheduled_on"].as_str()?, "%Y-%m-%d").ok()?;
    Some((format!("{project}/{series}"), day))
}

pub(super) struct Families<'a> {
    tasks: HashMap<&'a str, &'a Record>,
    runs: BTreeMap<String, Vec<(&'a Record, NaiveDate)>>,
}

impl<'a> Families<'a> {
    pub(super) fn new(records: &'a [Record]) -> Self {
        let mut tasks = HashMap::new();
        let mut runs = BTreeMap::<_, Vec<_>>::new();
        for record in records.iter().filter(|r| r.kind == "task") {
            tasks.insert(record.id.as_str(), record);
            if let Some((family, day)) = occurrence(&record.id, &record.value) {
                runs.entry(family).or_default().push((record, day));
            }
        }
        Self { tasks, runs }
    }

    fn fence(&self, id: &str) -> u64 {
        self.tasks
            .get(id)
            .into_iter()
            .map(|r| r.revision)
            .chain(self.history(id).iter().map(|(r, _)| r.revision))
            .max()
            .unwrap_or(0)
    }

    fn history(&self, id: &str) -> &[(&'a Record, NaiveDate)] {
        self.runs.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    fn issue(&self, id: &str) -> Option<&'static str> {
        let history = self.history(id);
        if history.is_empty() {
            return None;
        }
        let mut days = HashSet::new();
        if history.iter().any(|(_, day)| !days.insert(day)) {
            return Some("duplicate_published_run");
        }
        let Some(master) = self.tasks.get(id) else {
            return Some("missing_series");
        };
        if master.deleted || master.value.is_null() || occurrence(id, &master.value).is_some() {
            return Some("missing_series");
        }
        if history
            .iter()
            .any(|(record, _)| !record.value["deleted_at"].is_null())
        {
            return Some("deleted_published_run");
        }
        if !plan_follows(
            &master.value,
            history.iter().map(|(record, _)| &record.value),
        ) {
            return Some("inconsistent_plan");
        }
        None
    }

    pub(super) fn issues(&self) -> Vec<Value> {
        self.runs
            .keys()
            .filter_map(|id| {
                self.issue(id)
                    .map(|reason| json!({"id":id,"reason":reason}))
            })
            .collect()
    }

    pub(super) fn rejected(
        &self,
        changes: &[Change],
        fences: &BTreeMap<String, u64>,
        reject_dependencies: bool,
    ) -> (HashSet<usize>, Vec<Value>, Vec<Value>) {
        let mut groups = BTreeMap::<String, Vec<usize>>::new();
        let incoming_series: HashSet<_> = changes
            .iter()
            .filter(|change| change.kind == "task")
            .filter_map(|change| occurrence(&change.id, &change.value).map(|(id, _)| id))
            .collect();
        for (index, change) in changes.iter().enumerate().filter(|(_, c)| c.kind == "task") {
            let stored = self.tasks.get(change.id.as_str()).map(|r| &r.value);
            let family = stored
                .and_then(|v| occurrence(&change.id, v))
                .or_else(|| occurrence(&change.id, &change.value))
                .map(|(id, _)| id)
                .or_else(|| {
                    (self.runs.contains_key(&change.id)
                        || incoming_series.contains(&change.id)
                        || fences.contains_key(&change.id)
                        || stored.is_some_and(has_rule)
                        || has_rule(&change.value))
                    .then(|| change.id.clone())
                });
            if let Some(family) = family {
                groups.entry(family).or_default().push(index);
            }
        }
        let mut rejected = HashSet::new();
        let mut grouped = Vec::new();
        let mut legacy = Vec::new();
        for (id, members) in groups {
            let proposal = members.iter().map(|i| &changes[*i]).collect::<Vec<_>>();
            let reason = self
                .refusal(&id, &proposal, fences.get(&id).copied())
                .or_else(|| {
                    (reject_dependencies
                        && proposal.iter().any(|change| {
                            self.tasks
                                .get(change.id.as_str())
                                .is_none_or(|record| record.value != change.value)
                        }))
                    .then_some(DEPENDENT_RECORDS)
                });
            if let Some(reason) = reason {
                let master = proposal.iter().find(|c| c.id == id);
                grouped.push(json!({"id":id,"reason":reason,"revision":self.fence(&id)}));
                if let Some(change) = master {
                    let hint = if reason == DEPENDENT_RECORDS {
                        dependency_conflict(change)
                    } else {
                        refused_change(change, self.tasks.get(id.as_str()).copied())
                    };
                    legacy.push(hint);
                }
                rejected.extend(members);
            }
        }
        (rejected, grouped, legacy)
    }

    fn refusal(&self, id: &str, proposal: &[&Change], fence: Option<u64>) -> Option<&'static str> {
        let mut effective = Vec::new();
        for change in proposal {
            let stored = self.tasks.get(change.id.as_str());
            if stored.is_some_and(|r| r.value == change.value) {
                continue;
            }
            if stored.is_some_and(|r| occurrence(&change.id, &r.value).is_some()) {
                return Some("immutable_published_run");
            }
            effective.push(change);
        }
        if effective.is_empty() {
            return None;
        }
        if let Some(reason) = self.issue(id) {
            return Some(reason);
        }
        let Some(fence) = fence else {
            return Some("recurrence_upgrade_required");
        };
        if fence != self.fence(id)
            || effective
                .iter()
                .any(|c| self.tasks.get(c.id.as_str()).map_or(0, |r| r.revision) != c.base_revision)
        {
            return Some("stale_family");
        }
        let Some(master) = proposal.iter().find(|c| c.id == id) else {
            return Some("missing_series_change");
        };
        if occurrence(id, &master.value).is_some() {
            return Some("missing_series_change");
        }
        let history = self.history(id);
        if master.value.is_null() && !history.is_empty() {
            return Some("published_history_requires_series");
        }
        let mut days: HashSet<_> = history.iter().map(|(_, day)| *day).collect();
        let mut runs = Vec::new();
        for change in effective.into_iter().filter(|c| c.id != id) {
            let Some((series, day)) = occurrence(&change.id, &change.value) else {
                return Some("invalid_run");
            };
            if series != id
                || !change.value["deleted_at"].is_null()
                || self.tasks.contains_key(change.id.as_str())
            {
                return Some("invalid_run");
            }
            if !days.insert(day) {
                return Some("run_already_published");
            }
            runs.push(&change.value);
        }
        if !runs.is_empty() && master.value.is_null() {
            return Some("missing_series_change");
        }
        if !plan_follows(
            &master.value,
            history.iter().map(|(record, _)| &record.value).chain(runs),
        ) {
            return Some("inconsistent_plan");
        }
        None
    }
}

fn has_rule(value: &Value) -> bool {
    !value["extensions"][RECURRENCE_KEY].is_null()
}

fn plan_follows<'a>(master: &Value, mut runs: impl Iterator<Item = &'a Value>) -> bool {
    if !master["deleted_at"].is_null() {
        return true;
    }
    let Some(extensions) = master["extensions"].as_object() else {
        return true;
    };
    let Ok(Some(rule)) = Recurrence::from_extensions(extensions) else {
        return !has_rule(master);
    };
    let Some(plan) = master["planned_on"]
        .as_str()
        .and_then(|raw| NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok())
    else {
        return false;
    };
    runs.all(|value| {
        let Some(scheduled) =
            value["extensions"][RECURRENCE_OCCURRENCE_KEY]["scheduled_on"].as_str()
        else {
            return false;
        };
        let Some(completed) = value["completed_at"].as_str() else {
            return false;
        };
        rule.after_occurrence(scheduled, completed)
            .is_ok_and(|minimum| plan >= minimum)
    })
}
