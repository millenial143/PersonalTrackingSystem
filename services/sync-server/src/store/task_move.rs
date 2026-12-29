use super::*;
use pts_domain::task_move::{self as planner, Intent, LinkProof, Projection};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MoveRequest {
    Move {
        intent: Intent,
        members: Vec<Uuid>,
        source_order: Vec<Uuid>,
        target_order: Vec<Uuid>,
        fences: BTreeMap<String, u64>,
    },
    Seed {
        id: Uuid,
        retired: Vec<String>,
    },
}

impl MoveRequest {
    fn id(&self) -> Uuid {
        match self {
            Self::Move { intent, .. } => intent.id,
            Self::Seed { id, .. } => *id,
        }
    }
}

#[derive(Serialize)]
struct JournalEntry {
    seq: u64,
    id: Uuid,
    keys: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<Uuid>,
    members: Vec<Uuid>,
    links: Vec<LinkProof>,
}

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS retired_tasks(id TEXT PRIMARY KEY NOT NULL);
         CREATE TABLE IF NOT EXISTS task_moves(
           seq INTEGER PRIMARY KEY,
           id TEXT NOT NULL UNIQUE,
           event TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS ready_recording_task
           ON recordings(task_id) WHERE kind='task' AND state='ready';",
    )?;
    Ok(())
}

pub(super) fn sequence(conn: &Connection) -> Result<u64> {
    let seq: i64 = conn.query_row("SELECT COALESCE(MAX(seq),0) FROM task_moves", [], |row| {
        row.get(0)
    })?;
    Ok(seq as u64)
}

pub(super) fn check_capability(accepts_move: bool, seq: u64) -> Result<()> {
    if !accepts_move && seq != 0 {
        return Err(Error::conflict(
            "TASK_MOVE_UPGRADE_REQUIRED",
            "Update the desktop client to synchronize task moves",
        ));
    }
    Ok(())
}

pub(super) fn retired(conn: &Connection) -> Result<BTreeSet<String>> {
    Ok(conn
        .prepare("SELECT id FROM retired_tasks ORDER BY id")?
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

pub(super) fn snapshot_fields(
    conn: &Connection,
    after: Option<u64>,
    out: &mut Value,
) -> Result<()> {
    out["move_seq"] = json!(sequence(conn)?);
    let retired_keys: Vec<_> = retired(conn)?
        .into_iter()
        .map(|id| format!("task:{id}"))
        .collect();
    out["retired_task_keys"] = json!(retired_keys);

    let mut moves = Vec::new();
    if let Some(after) = after.and_then(|seq| i64::try_from(seq).ok()) {
        let bytes: i64 = conn.query_row(
            "SELECT COALESCE(SUM(length(CAST(event AS BLOB))),0) FROM task_moves WHERE seq>?1",
            [after],
            |row| row.get(0),
        )?;
        if bytes > SNAPSHOT_LIMIT as i64 {
            return Err(Error::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "LIMIT_EXCEEDED",
                "Task move journal exceeds the snapshot limit",
            ));
        }
        let mut stmt = conn.prepare("SELECT event FROM task_moves WHERE seq>?1 ORDER BY seq")?;
        for event in stmt.query_map([after], |row| row.get::<_, String>(0))? {
            moves.push(serde_json::from_str::<Value>(&event?)?);
        }
    }
    out["moves"] = json!(moves);
    Ok(())
}

pub(super) fn references_retired(change: &Change, retired: &BTreeSet<String>) -> bool {
    if change.kind != "task" {
        return false;
    }
    let project = change.id.split_once('/').map_or("", |(project, _)| project);
    let parent = change.value["parent_task_id"]
        .as_str()
        .map(|parent| format!("{project}/{parent}"));
    let series = recurrence::occurrence(&change.id, &change.value).map(|(series, _)| series);
    retired.contains(&change.id)
        || parent.is_some_and(|id| retired.contains(&id))
        || series.is_some_and(|id| retired.contains(&id))
}

fn put_final(conn: &Connection, key: &str, value: &Value) -> Result<()> {
    let (kind, id) = key
        .split_once(':')
        .ok_or_else(|| Error::bad("Invalid move key"))?;
    let change = Change {
        kind: kind.into(),
        id: id.into(),
        base_revision: 0,
        value: value.clone(),
    };
    validate_change(&change)?;
    put(conn, kind, id, value)?;
    Ok(())
}

fn append_event(
    conn: &Connection,
    event: JournalEntry,
    after: u64,
    applied: BTreeSet<String>,
) -> Result<Value> {
    conn.execute(
        "INSERT INTO task_moves(seq,id,event) VALUES(?1,?2,?3)",
        params![
            event.seq as i64,
            event.id.to_string(),
            serde_json::to_string(&event)?
        ],
    )?;
    let mut response = snapshot_since(conn, Some(after))?;
    let mut acknowledged = Vec::new();
    for key in applied {
        let (kind, id) = key
            .split_once(':')
            .ok_or_else(|| Error::bad("Invalid move key"))?;
        let record =
            record(conn, kind, id)?.ok_or_else(|| Error::bad("Applied move record is missing"))?;
        acknowledged.push(json!({"kind":kind,"id":id,"revision":record.revision}));
    }
    response["applied"] = json!(acknowledged);
    response["conflicts"] = json!([]);
    response["move_result"] = json!({"status":"applied","id":event.id,"seq":event.seq});
    check_response_size(&response)?;
    Ok(response)
}

pub(super) fn apply(
    tx: &mut Transaction<'_>,
    input: &SyncRequest,
    operation: &MoveRequest,
    stored: &[Record],
    retired: &BTreeSet<String>,
    needs_binding: bool,
    move_seq: u64,
) -> Result<Value> {
    let proposal = tx.savepoint()?;
    match apply_proposal(
        &proposal,
        input,
        operation,
        stored,
        retired,
        needs_binding,
        move_seq,
    ) {
        Ok(response) => {
            proposal.commit()?;
            Ok(response)
        }
        Err(error)
            if matches!(
                error.status,
                StatusCode::UNPROCESSABLE_ENTITY | StatusCode::CONFLICT
            ) =>
        {
            // Drop rolls back the proposal. Its refusal receipt is stored by the caller.
            drop(proposal);
            let mut response = snapshot_since(tx, Some(move_seq))?;
            response["applied"] = json!([]);
            response["conflicts"] = json!([]);
            response["move_result"] =
                json!({"status":"conflict","id":operation.id(),"reason":error.message});
            check_response_size(&response)?;
            Ok(response)
        }
        Err(error) => Err(error),
    }
}

fn apply_proposal(
    conn: &Connection,
    input: &SyncRequest,
    operation: &MoveRequest,
    stored: &[Record],
    retired: &BTreeSet<String>,
    needs_binding: bool,
    move_seq: u64,
) -> Result<Value> {
    validate_changes(&input.changes)?;
    instruction_modules::validate_floor(input)?;
    let id = operation.id();
    let seen: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_moves WHERE id=?1)",
        [id.to_string()],
        |row| row.get(0),
    )?;
    if seen {
        return Err(Error::bad("Move ID was already committed"));
    }
    let personal = input.personal_project_id.to_string();
    let prior: BTreeMap<_, _> = stored
        .iter()
        .map(|row| (format!("{}:{}", row.kind, row.id), row))
        .collect();
    let revision_at = |key: &str| prior.get(key).map_or(0, |row| row.revision);
    let mut applied = BTreeSet::new();
    for change in &input.changes {
        let key = format!("{}:{}", change.kind, change.id);
        if revision_at(&key) != change.base_revision {
            return Err(Error::bad("A pre-move record revision changed"));
        }
        if instruction_modules::is_downgrade(change, prior.get(&key).copied()) {
            return Err(Error::bad(
                "Pre-move changes cannot replace instruction modules with legacy text",
            ));
        }
        if references_retired(change, retired) {
            return Err(Error::bad(
                "A pre-move record references a retired task address",
            ));
        }
        if change.kind == "task" && change.value.is_null() {
            return Err(Error::bad("Pre-move changes cannot omit an existing task"));
        }
        applied.insert(key);
    }
    let families = recurrence::Families::new(stored);
    let (rejected, _, _) = families.rejected(&input.changes, &input.recurrence_bases, false);
    if !rejected.is_empty() {
        return Err(Error::bad(
            "Pre-move changes violate a recurrence fence or published history",
        ));
    }
    let seq = move_seq
        .checked_add(1)
        .filter(|seq| *seq <= i64::MAX as u64)
        .ok_or_else(|| Error::bad("Move sequence exhausted"))?;

    let mut new_retired = BTreeSet::new();
    match operation {
        MoveRequest::Move { fences, .. } => {
            if fences.len() > RECORD_LIMIT
                || fences
                    .iter()
                    .any(|(key, revision)| revision_at(key) != *revision)
                || applied.iter().any(|key| !fences.contains_key(key))
            {
                return Err(Error::bad("Move record fences changed or are incomplete"));
            }
        }
        MoveRequest::Seed { retired: keys, .. } => {
            if !needs_binding
                || !stored.is_empty()
                || !retired.is_empty()
                || move_seq != 0
                || revision(conn)? != 0
            {
                return Err(Error::bad("Task move seed requires a pristine server"));
            }
            if input.changes.len().saturating_add(keys.len()) > RECORD_LIMIT
                || input.changes.iter().any(|change| change.value.is_null())
            {
                return Err(Error::bad("Invalid task move seed projection"));
            }
            for key in keys {
                let (project, task) = key
                    .strip_prefix("task:")
                    .and_then(|id| id.split_once('/'))
                    .ok_or_else(|| Error::bad("Invalid retired task key"))?;
                if uuid(project)?.to_string() != project
                    || uuid(task)?.to_string() != task
                    || applied.contains(key)
                    || !new_retired.insert(format!("{project}/{task}"))
                {
                    return Err(Error::bad("Invalid, live or duplicate retired task key"));
                }
            }
            if input
                .changes
                .iter()
                .any(|change| references_retired(change, &new_retired))
            {
                return Err(Error::bad(
                    "Seed projection references a retired task address",
                ));
            }
        }
    }

    if needs_binding {
        conn.execute(
            "INSERT INTO meta VALUES('database_id',?1),('personal_project_id',?2)",
            params![input.database_id.to_string(), personal],
        )?;
    }
    for change in &input.changes {
        let key = format!("{}:{}", change.kind, change.id);
        if prior
            .get(&key)
            .is_none_or(|record| record.value != change.value)
        {
            put(conn, &change.kind, &change.id, &change.value)?;
        }
    }
    let staged = records(conn)?;
    validate_graph(&staged, &personal)?;

    let mut event = JournalEntry {
        seq,
        id,
        keys: applied.clone(),
        from: None,
        to: None,
        members: vec![],
        links: vec![],
    };
    match operation {
        MoveRequest::Move {
            intent,
            members,
            source_order,
            target_order,
            fences,
        } => {
            let from = intent.from.to_string();
            let to = intent.to.to_string();
            for id in [&from, &to] {
                let key = format!("project:{id}");
                if !fences.contains_key(&key)
                    || !staged.iter().any(|r| {
                        r.kind == "project"
                            && r.id == *id
                            && !r.deleted
                            && r.value["project"]["archived_at"].is_null()
                    })
                {
                    return Err(Error::bad(
                        "A move project is unavailable or has no revision fence",
                    ));
                }
                event.keys.insert(key);
            }
            let before: Projection = staged
                .iter()
                .filter(|row| {
                    !row.deleted
                        && match row.kind.as_str() {
                            "task" => row
                                .id
                                .split_once('/')
                                .is_some_and(|(project, _)| project == from || project == to),
                            "order" => row.id == from || row.id == to,
                            _ => false,
                        }
                })
                .map(|row| (format!("{}:{}", row.kind, row.id), row.value.clone()))
                .collect();
            let plan = planner::plan(&before, intent).map_err(|error| Error::bad(error.message))?;
            if plan.members != *members
                || plan.source_order != *source_order
                || plan.target_order != *target_order
                || plan.scope.iter().any(|key| !fences.contains_key(key))
            {
                return Err(Error::bad(
                    "Task branch membership or project order changed",
                ));
            }
            for key in &plan.scope {
                let after = plan.after.get(key);
                if before.get(key) != after {
                    put_final(conn, key, after.unwrap_or(&Value::Null))?;
                    applied.insert(key.clone());
                }
            }
            for member in &plan.members {
                let source = format!("{from}/{member}");
                let target = format!("{to}/{member}");
                conn.execute("DELETE FROM retired_tasks WHERE id=?1", [&target])?;
                new_retired.insert(source);
                conn.execute(
                    "UPDATE recordings SET task_project_id=?1
                     WHERE kind='task' AND state='ready' AND task_id=?2
                       AND COALESCE(task_project_id,project_id)=?3",
                    params![to, member.to_string(), from],
                )?;
            }
            event.keys.extend(plan.scope);
            event.from = Some(intent.from);
            event.to = Some(intent.to);
            event.members = plan.members;
            event.links = plan.links;
        }
        MoveRequest::Seed { .. } => {
            for id in &new_retired {
                let key = format!("task:{id}");
                put_final(conn, &key, &Value::Null)?;
                event.keys.insert(key.clone());
                applied.insert(key);
            }
        }
    }
    for id in new_retired {
        conn.execute("INSERT INTO retired_tasks(id) VALUES(?1)", [id])?;
    }
    let final_rows = records(conn)?;
    validate_graph(&final_rows, &personal)?;
    let prior_issues = families.issues();
    if recurrence::Families::new(&final_rows)
        .issues()
        .iter()
        .any(|issue| !prior_issues.contains(issue))
    {
        return Err(Error::bad("Move would leave invalid recurrence history"));
    }
    instruction_modules::activate(conn, input.requires_instruction_modules == Some(true))?;
    append_event(conn, event, move_seq, applied)
}
