use super::*;
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Values = BTreeMap<String, Value>;
pub(super) type Revisions = BTreeMap<String, (u64, Value)>;
pub(super) const KIND: &str = "recurrence";

#[derive(Default)]
pub(super) struct Families(pub(super) BTreeMap<String, BTreeSet<String>>);

impl Families {
    pub(super) fn include(&mut self, key: &str, value: &Value) {
        let Some(id) = key.strip_prefix("task:") else {
            return;
        };
        if let Some((series, _)) = occurrence(id, value) {
            self.ensure(&series).insert(key.to_owned());
        } else if !value["extensions"][RECURRENCE_KEY].is_null() {
            self.ensure(id);
        }
    }

    pub(super) fn ensure(&mut self, id: &str) -> &mut BTreeSet<String> {
        let keys = self.0.entry(id.to_owned()).or_default();
        keys.insert(format!("task:{id}"));
        keys
    }
}

fn occurrence(id: &str, value: &Value) -> Option<(String, NaiveDate)> {
    let (project, _) = id.split_once('/')?;
    let marker = &value["extensions"][RECURRENCE_OCCURRENCE_KEY];
    let project = Uuid::parse_str(project).ok()?;
    let series = Uuid::parse_str(marker["series_id"].as_str()?).ok()?;
    let day = NaiveDate::parse_from_str(marker["scheduled_on"].as_str()?, "%Y-%m-%d").ok()?;
    Some((format!("{project}/{series}"), day))
}

pub(super) fn projection(keys: &BTreeSet<String>, values: &Values) -> Values {
    keys.iter()
        .filter_map(|key| values.get(key).map(|value| (key.clone(), value.clone())))
        .collect()
}

pub(super) fn from_baselines(baselines: &Revisions) -> Values {
    baselines
        .iter()
        .filter(|(_, (_, value))| !value.is_null())
        .map(|(key, (_, value))| (key.clone(), value.clone()))
        .collect()
}

pub(super) fn from_remote(records: &[Record]) -> Values {
    records
        .iter()
        .filter(|r| !r.deleted)
        .map(|r| (r.key(), r.value.clone()))
        .collect()
}

pub(super) fn baseline_fence(keys: &BTreeSet<String>, baselines: &Revisions) -> u64 {
    keys.iter()
        .filter_map(|key| baselines.get(key).map(|(revision, _)| *revision))
        .max()
        .unwrap_or(0)
}

pub(super) fn remote_family(keys: &BTreeSet<String>, records: &BTreeMap<String, &Record>) -> Value {
    let members: Vec<_> = keys
        .iter()
        .filter_map(|k| records.get(k).copied())
        .collect();
    let revision = members.iter().map(|r| r.revision).max().unwrap_or(0);
    let values: Values = members
        .iter()
        .filter(|r| !r.deleted)
        .map(|r| (r.key(), r.value.clone()))
        .collect();
    json!({"revision":revision,"value":values,"records":members})
}

pub(super) fn stored_conflicts(conn: &Connection, sid: &str) -> Result<BTreeMap<String, Value>> {
    let mut statement = conn
        .prepare("SELECT kind,id,json FROM sync_conflicts WHERE server=?1")
        .map_err(sql)?;
    let mut rows = BTreeMap::new();
    for row in statement
        .query_map([sid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql)?
    {
        let (kind, id, raw) = row.map_err(sql)?;
        rows.insert(format!("{kind}:{id}"), parse(&raw)?);
    }
    Ok(rows)
}

pub(super) fn clear(conn: &Connection, sid: &str, id: &str, keys: &BTreeSet<String>) -> Result<()> {
    conn.execute(
        "DELETE FROM sync_conflicts WHERE server=?1 AND kind=?2 AND id=?3",
        params![sid, KIND, id],
    )
    .map_err(sql)?;
    // Older versions held individual task conflicts for members of this family.
    for key in keys {
        conn.execute(
            "DELETE FROM sync_conflicts WHERE server=?1 AND kind='task' AND id=?2",
            params![sid, key.strip_prefix("task:").unwrap()],
        )
        .map_err(sql)?;
    }
    Ok(())
}

pub(super) fn retain(conn: &Connection, value: &Value) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_conflict_history(id,json) VALUES(?1,?2)",
        params![Uuid::new_v4().to_string(), encode(value)?],
    )
    .map_err(sql)?;
    Ok(())
}

pub(super) fn save(
    conn: &Connection,
    sid: &str,
    mut value: Value,
    previous: Option<&Value>,
) -> Result<()> {
    if previous.is_some_and(|prior| {
        ["local", "remote", "captured", "reason", "blocked"]
            .iter()
            .all(|key| prior[*key] == value[*key])
    }) {
        return Ok(());
    }
    value["detected_at"] = json!(now());
    value["server_id"] = json!(sid);
    retain(conn, &value)?;
    conn.execute(
        "INSERT INTO sync_conflicts(server,kind,id,json) VALUES(?1,?2,?3,?4)
         ON CONFLICT(server,kind,id) DO UPDATE SET json=excluded.json",
        params![sid, KIND, value["id"].as_str(), encode(&value)?],
    )
    .map_err(sql)?;
    Ok(())
}

pub(super) fn conflict(
    id: &str,
    local: &Values,
    remote: Value,
    captured: &Values,
    base: &Values,
) -> Value {
    json!({"kind":KIND,"id":id,"local":local,"remote":remote,"captured":captured,"base":base})
}

pub(super) fn archived(conn: &Connection) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id,json FROM sync_conflict_history WHERE json_extract(json,'$.kind')=?1 ORDER BY rowid DESC",
    ).map_err(sql)?;
    stmt.query_map([KIND], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })
    .map_err(sql)?
    .map(|row| {
        let (id, raw) = row.map_err(sql)?;
        let mut value: Value = parse(&raw)?;
        value["archive_id"] = json!(id);
        Ok(value)
    })
    .collect()
}

pub(super) fn actions(keys: &BTreeSet<String>, live: &Values, chosen: &Values) -> Vec<Record> {
    keys.iter()
        .filter_map(|key| {
            if live.get(key) == chosen.get(key) {
                return None;
            }
            let (_, id) = key.split_once(':')?;
            let value = chosen.get(key).cloned().unwrap_or(Value::Null);
            // These are local-only writes. Real server revisions go into baselines separately.
            Some(Record {
                kind: "task".into(),
                id: id.into(),
                revision: 1,
                deleted: value.is_null(),
                value,
            })
        })
        .collect()
}

pub(super) fn prefer_local(
    id: &str,
    local: &Values,
    remote: &Values,
    remote_records: &[Record],
) -> Result<Values> {
    let master = format!("task:{id}");
    let mut chosen = remote.clone();
    match local.get(&master) {
        Some(value) => {
            chosen.insert(master.clone(), value.clone());
        }
        None => {
            chosen.remove(&master);
        }
    }
    let mut days: HashSet<_> = remote
        .iter()
        .filter_map(|(key, value)| {
            occurrence(key.strip_prefix("task:")?, value).map(|(_, day)| day)
        })
        .collect();
    let published_ids: HashSet<_> = remote_records.iter().map(Record::key).collect();
    for (key, value) in local {
        let Some((_, day)) = occurrence(key.strip_prefix("task:").unwrap(), value) else {
            continue;
        };
        if !published_ids.contains(key) && days.insert(day) {
            chosen.insert(key.clone(), value.clone());
        }
    }
    advance_plan(&mut chosen, &master)?;
    Ok(chosen)
}

fn advance_plan(chosen: &mut Values, master: &str) -> Result<()> {
    let Some(value) = chosen.get(master) else {
        return Ok(());
    };
    if !value["deleted_at"].is_null() {
        return Ok(());
    }
    let Some(extensions) = value["extensions"].as_object() else {
        return Ok(());
    };
    let Some(rule) = Recurrence::from_extensions(extensions)? else {
        return Ok(());
    };
    let mut lower_bound = None;
    for (key, value) in chosen.iter().filter(|(key, _)| key.as_str() != master) {
        if occurrence(key.strip_prefix("task:").unwrap(), value).is_none() {
            continue;
        }
        let scheduled = value["extensions"][RECURRENCE_OCCURRENCE_KEY]["scheduled_on"]
            .as_str()
            .ok_or_else(|| bad("Некорректная плановая дата повтора"))?;
        let completed = value["completed_at"]
            .as_str()
            .ok_or_else(|| bad("Некорректная дата завершения повтора"))?;
        let next = rule.after_occurrence(scheduled, completed)?;
        lower_bound = Some(lower_bound.map_or(next, |day: NaiveDate| day.max(next)));
    }
    if let Some(minimum) = lower_bound {
        let value = chosen.get_mut(master).unwrap();
        let next = rule.on_or_after(minimum)?;
        if value["planned_on"]
            .as_str()
            .and_then(|raw| NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok())
            .is_none_or(|date| date < next)
        {
            let next = next.to_string();
            value["planned_on"] = json!(next);
            if value["extensions"].get(PLANNED_DATES_KEY).is_some() {
                value["extensions"][PLANNED_DATES_KEY] = json!([next]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_resolution_uses_canonical_run_identity_and_preserves_wire_values() {
        let project = Uuid::new_v4();
        let series = Uuid::new_v4();
        let id = format!("{project}/{series}");
        let master_key = format!("task:{id}");
        let published_id = format!("{project}/{}", Uuid::new_v4());
        let local_key = format!("task:{project}/{}", Uuid::new_v4());
        let master = json!({
            "planned_on":"+2026-1-04",
            "extensions":{"pts.recurrence":{"kind":"interval","every_days":1,"start_on":"2026-01-03","timezone":"UTC"}}
        });
        let published = json!({
            "completed_at":"2026-01-03T12:00:00Z",
            "extensions":{"pts.recurrence_occurrence":{"series_id":series,"scheduled_on":"2026-01-03"}},
            "outcome":"Published"
        });
        let mut alternative = published.clone();
        alternative["extensions"][RECURRENCE_OCCURRENCE_KEY] = json!({
            "series_id":series.simple().to_string().to_uppercase(), "scheduled_on":"+2026-1-03"
        });
        alternative["outcome"] = json!("Alternative");
        let local = Values::from([
            (master_key.clone(), master.clone()),
            (local_key.clone(), alternative.clone()),
        ]);
        let mut index = Families::default();
        index.include(&local_key, &alternative);
        assert!(index.0[&id].contains(&local_key));
        let row = Record {
            kind: "task".into(),
            id: published_id,
            revision: 1,
            value: published.clone(),
            deleted: false,
        };
        let remote = Values::from([(master_key.clone(), master.clone()), (row.key(), published)]);
        assert_eq!(prefer_local(&id, &local, &remote, &[row]).unwrap(), remote);
    }
}
