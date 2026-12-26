use super::*;
use crate::SqlStore;
use pts_domain::task_move::{self, Intent, LinkProof, Plan, Projection, task_key};
use std::collections::BTreeSet;

const OUTBOX_LIMIT: usize = 64 * 1024 * 1024;
pub(super) const CONFLICT_KIND: &str = "move";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JournalEntry {
    pub seq: u64,
    pub id: Uuid,
    pub keys: Vec<String>,
    #[serde(default)]
    pub from: Option<Uuid>,
    #[serde(default)]
    pub to: Option<Uuid>,
    pub members: Vec<Uuid>,
    pub links: Vec<LinkProof>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Frame {
    intent: Intent,
    before: Projection,
    after: Projection,
    scope: BTreeSet<String>,
    members: Vec<Uuid>,
    source_order: Vec<Uuid>,
    target_order: Vec<Uuid>,
}

fn schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS move_outbox(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,frame TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS move_retired(key TEXT PRIMARY KEY NOT NULL);
        CREATE TABLE IF NOT EXISTS move_cursors(server TEXT PRIMARY KEY NOT NULL,seq INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS move_superseded(server TEXT PRIMARY KEY NOT NULL);",
    ).map_err(sql)
}

fn protect(conn: &Connection) -> Result<()> {
    schema(conn)?;
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql)?;
    if version < 2 {
        conn.pragma_update(None, "user_version", 2).map_err(sql)?;
    }
    Ok(())
}

fn frames(conn: &Connection) -> Result<Vec<Frame>> {
    schema(conn)?;
    let mut statement = conn
        .prepare("SELECT frame FROM move_outbox ORDER BY seq")
        .map_err(sql)?;
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(sql)?
        .map(|r| parse(&r.map_err(sql)?))
        .collect()
}

pub(super) fn ready(conn: &Connection, sid: &str) -> Result<bool> {
    schema(conn)?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT frame FROM move_outbox ORDER BY seq LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    let Some(raw) = raw else { return Ok(false) };
    let frame: Frame = parse(&raw)?;
    for hold in holds(conn, sid)? {
        if !frame.scope.is_disjoint(&keys(&hold)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn project_root(conn: &Connection, project: Uuid) -> Result<Option<PathBuf>> {
    let path: Option<String> = conn
        .query_row(
            "SELECT path FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    let root = PathBuf::from(path);
    if !root.is_absolute()
        || root.canonicalize().ok().as_ref() != Some(&root)
        || !database::project_marker(&root)
            .ok()
            .flatten()
            .is_some_and(|marker| marker.project_id == project)
    {
        return Err(ApiError::field(
            "file_links",
            "Нельзя подтвердить локальную папку проекта со ссылками",
        ));
    }
    Ok(Some(root))
}

fn rebase_links(conn: &Connection, before: &Projection, intent: &mut Intent) -> Result<()> {
    for member in task_move::members(before, intent)? {
        let links: Vec<FileLink> =
            decode(before[&task_key(intent.from, member)]["file_links"].clone())?;
        if links.is_empty() {
            continue;
        }
        let from = project_root(conn, intent.from)?
            .ok_or_else(|| ApiError::field("file_links", "Исходная папка не подключена"))?;
        let to = project_root(conn, intent.to)?
            .ok_or_else(|| ApiError::field("file_links", "Папка назначения не подключена"))?;
        let rebased = links
            .into_iter()
            .map(|item| {
                let original = from
                    .join(&item.path)
                    .canonicalize()
                    .map_err(|_| ApiError::field("file_links", "Исходная ссылка недоступна"))?;
                if !original.starts_with(&from) {
                    return Err(ApiError::field(
                        "file_links",
                        "Исходная ссылка выходит за папку проекта",
                    ));
                }
                let path = original
                    .strip_prefix(&to)
                    .ok()
                    .and_then(Path::to_str)
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| {
                        ApiError::field("file_links", "Та же ссылка недоступна в папке назначения")
                    })?;
                Ok(FileLink {
                    path: path.into(),
                    label: item.label,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        intent.links.insert(member, rebased);
    }
    Ok(())
}

fn project_dependencies(
    before: &Projection,
    projects: impl IntoIterator<Item = Uuid>,
) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for project in projects {
        let mut next = Some(project.to_string());
        while let Some(project) = next {
            let key = format!("project:{project}");
            if !result.insert(key.clone()) {
                break;
            }
            next = before
                .get(&key)
                .and_then(|v| v["parent_project_id"].as_str())
                .map(str::to_owned);
        }
    }
    result
}

fn project_scope(values: &Projection, scope: &BTreeSet<String>) -> Projection {
    scope
        .iter()
        .filter_map(|key| values.get(key).map(|v| (key.clone(), v.clone())))
        .collect()
}

fn frame(full: &Projection, intent: Intent, plan: Plan, personal: Uuid) -> Frame {
    let mut scope: BTreeSet<_> = plan.scope.into_iter().collect();
    let dependencies = project_dependencies(full, [intent.from, intent.to, personal]);
    scope.extend(dependencies.iter().cloned());
    let mut after = plan.after;
    after.extend(project_scope(full, &dependencies));
    Frame {
        intent,
        before: project_scope(full, &scope),
        after,
        scope,
        members: plan.members,
        source_order: plan.source_order,
        target_order: plan.target_order,
    }
}

fn write_projection(
    conn: &Connection,
    scope: &BTreeSet<String>,
    values: &Projection,
) -> Result<()> {
    let mut records: Vec<_> = scope
        .iter()
        .map(|key| {
            let (kind, id) = key
                .split_once(':')
                .ok_or_else(|| bad("Некорректный ключ переноса"))?;
            let value = values.get(key).cloned().unwrap_or(Value::Null);
            Ok(Record {
                kind: kind.into(),
                id: id.into(),
                revision: 1,
                deleted: value.is_null(),
                value,
            })
        })
        .collect::<Result<_>>()?;
    records.sort_by_key(|r| {
        let rank = match r.kind.as_str() {
            "project" => 0,
            "task" => 1,
            "order" => 2,
            _ => 3,
        };
        if r.deleted { 7 - rank } else { rank }
    });
    for record in records {
        apply_record(conn, &record)?;
    }
    Ok(())
}

fn retire(conn: &Connection, frame: &Frame) -> Result<()> {
    for id in &frame.members {
        conn.execute(
            "INSERT OR IGNORE INTO move_retired VALUES (?1)",
            [task_key(frame.intent.from, *id)],
        )
        .map_err(sql)?;
        conn.execute(
            "DELETE FROM move_retired WHERE key=?1",
            [task_key(frame.intent.to, *id)],
        )
        .map_err(sql)?;
    }
    Ok(())
}

fn append(conn: &Connection, frame: &Frame) -> Result<()> {
    let raw = encode(frame)?;
    let used: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(length(CAST(frame AS BLOB))),0) FROM move_outbox",
            [],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if (used as usize).saturating_add(raw.len()) > OUTBOX_LIMIT {
        return Err(bad(
            "Очередь перемещений превышает 64 MiB. Сначала синхронизируйте базу.",
        ));
    }
    conn.execute(
        "INSERT INTO move_outbox(id,frame) VALUES(?1,?2)",
        params![frame.intent.id.to_string(), raw],
    )
    .map_err(sql)?;
    Ok(())
}

pub(crate) fn local(store: &SqlStore<'_>, input: MoveTask) -> Result<Value> {
    store.writable_project(input.project_id)?;
    store.writable_project(input.target_project_id)?;
    store.expected(input.project_id, input.task_id, &input.expected_etag)?;
    if input.project_id == input.target_project_id {
        return Err(ApiError::field(
            "target_project_id",
            "Выберите другой проект",
        ));
    }
    let conn = store.conn;
    super::schema(conn)?;
    let full = export(conn)?;
    let personal = store.personal()?;
    let mut intent = Intent {
        id: input.request_id,
        from: input.project_id,
        to: input.target_project_id,
        root: input.task_id,
        at: now(),
        links: BTreeMap::new(),
    };
    rebase_links(conn, &full, &mut intent)?;
    let plan = task_move::plan(&full, &intent)?;
    let frame = frame(&full, intent, plan, personal);
    let mut statement = conn
        .prepare("SELECT kind,id FROM sync_conflicts")
        .map_err(sql)?;
    for row in statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(sql)?
    {
        let (kind, id) = row.map_err(sql)?;
        if kind == CONFLICT_KIND
            || frame.scope.contains(&format!("{kind}:{id}"))
            || (kind == "recurrence" && frame.scope.contains(&format!("task:{id}")))
        {
            return Err(bad(
                "Сначала разрешите конфликт синхронизации, затрагивающий перенос",
            ));
        }
    }
    drop(statement);
    protect(conn)?;
    let changed: BTreeSet<_> = frame
        .scope
        .iter()
        .filter(|key| frame.before.get(*key) != frame.after.get(*key))
        .cloned()
        .collect();
    write_projection(conn, &changed, &frame.after)?;
    validate_graph(&export(conn)?, personal)?;
    retire(conn, &frame)?;
    append(conn, &frame)?;
    Ok(json!(store.task(input.target_project_id, input.task_id)?))
}

pub(super) fn cursor(conn: &Connection, sid: &str) -> Result<u64> {
    schema(conn)?;
    Ok(conn
        .query_row("SELECT seq FROM move_cursors WHERE server=?1", [sid], |r| {
            r.get::<_, i64>(0)
        })
        .optional()
        .map_err(sql)?
        .unwrap_or(0) as u64)
}

fn set_cursor(conn: &Connection, sid: &str, seq: u64) -> Result<()> {
    conn.execute(
        "INSERT INTO move_cursors(server,seq) VALUES(?1,?2)
         ON CONFLICT(server) DO UPDATE SET seq=MAX(seq,excluded.seq)",
        params![
            sid,
            i64::try_from(seq).map_err(|_| bad("Некорректная ревизия перемещения"))?
        ],
    )
    .map_err(sql)?;
    Ok(())
}

pub(super) fn check_upgrade(conn: &Connection, snapshot: &Snapshot) -> Result<()> {
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(sql)?;
    let has_moves = if version == 3 {
        schema(conn)?;
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM move_outbox UNION SELECT 1 FROM move_retired
            UNION SELECT 1 FROM move_cursors WHERE seq>0 UNION SELECT 1 FROM move_superseded)",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(sql)?
    } else {
        version == 2
    };
    if has_moves && !snapshot.supports_moves() {
        return Err(bad(
            "Обновите сервер синхронизации: эта база содержит перемещения задач",
        ));
    }
    if has_moves {
        schema(conn)?;
        let sid = snapshot.server_id.to_string();
        let superseded: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM move_superseded WHERE server=?1)",
                [&sid],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if superseded {
            return Err(bad(
                "Эта привязка заменена после начального заполнения другого сервера",
            ));
        }
        let known: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_baselines WHERE server=?1
             UNION SELECT 1 FROM sync_pending WHERE server=?1
             UNION SELECT 1 FROM move_cursors WHERE server=?1)",
                [&sid],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if !known {
            let other: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sync_baselines WHERE server<>?1
                 UNION SELECT 1 FROM sync_pending WHERE server<>?1
                 UNION SELECT 1 FROM move_cursors WHERE server<>?1)",
                    [&sid],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            let unresolved: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sync_conflicts WHERE kind='move')",
                    [],
                    |r| r.get(0),
                )
                .map_err(sql)?;
            if other && (snapshot.database_id.is_some() || unresolved) {
                return Err(bad(
                    "Для перемещённой базы выбран другой непустой сервер или остались нерешённые переносы",
                ));
            }
        }
    }
    Ok(())
}

fn is_task_key(key: &str) -> bool {
    key.strip_prefix("task:")
        .and_then(|id| id.split_once('/'))
        .is_some_and(|(project, task)| {
            Uuid::parse_str(project).is_ok() && Uuid::parse_str(task).is_ok()
        })
}

pub(super) fn validate_metadata(snapshot: &Snapshot) -> Result<()> {
    if snapshot.move_seq > i64::MAX as u64
        || !snapshot.supports_moves()
            && (snapshot.move_seq != 0
                || !snapshot.moves.is_empty()
                || !snapshot.retired_task_keys.is_empty()
                || !snapshot.move_result.is_null())
        || snapshot.moves.len() > MAX_RECORDS
        || snapshot.retired_task_keys.len() > MAX_RECORDS
        || snapshot
            .moves
            .windows(2)
            .any(|pair| pair[0].seq.checked_add(1) != Some(pair[1].seq))
        || snapshot
            .moves
            .last()
            .is_some_and(|last| last.seq != snapshot.move_seq)
    {
        return Err(bad("Некорректный журнал перемещений"));
    }
    let retired: BTreeSet<_> = snapshot.retired_task_keys.iter().collect();
    if retired.len() != snapshot.retired_task_keys.len()
        || retired.iter().any(|key| !is_task_key(key))
        || snapshot
            .records
            .iter()
            .any(|record| !record.deleted && retired.contains(&record.key()))
    {
        return Err(bad("Некорректные прежние адреса перемещённых задач"));
    }
    for entry in &snapshot.moves {
        let keys: BTreeSet<_> = entry.keys.iter().collect();
        if entry.seq == 0
            || entry.from.is_some() != entry.to.is_some()
            || entry.from.is_some() && (entry.from == entry.to || entry.members.is_empty())
            || entry.from.is_none() && (!entry.members.is_empty() || !entry.links.is_empty())
            || entry.keys.len() > MAX_RECORDS
            || keys.len() != entry.keys.len()
            || entry.keys.iter().any(|key| {
                !(is_task_key(key)
                    || key.split_once(':').is_some_and(|(kind, id)| {
                        matches!(kind, "project" | "order") && Uuid::parse_str(id).is_ok()
                            || kind == "template"
                    }))
            })
            || entry.members.iter().any(|id| {
                entry.from.zip(entry.to).is_none_or(|(from, to)| {
                    !keys.contains(&task_key(from, *id)) || !keys.contains(&task_key(to, *id))
                })
            })
        {
            return Err(bad("Некорректная запись журнала перемещений"));
        }
    }
    Ok(())
}

fn retired(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn
        .prepare("SELECT key FROM move_retired ORDER BY key")
        .map_err(sql)?;
    statement
        .query_map([], |r| r.get(0))
        .map_err(sql)?
        .collect::<std::result::Result<_, _>>()
        .map_err(sql)
}

fn replace_retired(conn: &Connection, keys: &[String], queue: &[Frame]) -> Result<()> {
    conn.execute("DELETE FROM move_retired", []).map_err(sql)?;
    for key in keys {
        conn.execute("INSERT INTO move_retired VALUES(?1)", [key])
            .map_err(sql)?;
    }
    for frame in queue {
        retire(conn, frame)?;
    }
    Ok(())
}

pub(super) fn restore(conn: &Connection, snapshot: &Snapshot) -> Result<()> {
    if snapshot.supports_moves() {
        schema(conn)?;
        set_cursor(conn, &snapshot.server_id.to_string(), snapshot.move_seq)?;
        if snapshot.move_seq > 0 {
            protect(conn)?;
            replace_retired(conn, &snapshot.retired_task_keys, &[])?;
        }
    }
    Ok(())
}

fn holds(conn: &Connection, sid: &str) -> Result<Vec<Value>> {
    let mut statement = conn
        .prepare("SELECT json FROM sync_conflicts WHERE server=?1 AND kind='move' ORDER BY id")
        .map_err(sql)?;
    statement
        .query_map([sid], |row| row.get::<_, String>(0))
        .map_err(sql)?
        .map(|r| parse(&r.map_err(sql)?))
        .collect()
}

fn keys(value: &Value) -> Result<BTreeSet<String>> {
    decode(value["keys"].clone())
}

fn touched(key: &str, from: Uuid, to: Uuid) -> bool {
    let Some((kind, id)) = key.split_once(':') else {
        return false;
    };
    let project = match kind {
        "task" => id.split_once('/').map(|(project, _)| project),
        "order" => Some(id),
        _ => None,
    };
    project
        .and_then(|id| Uuid::parse_str(id).ok())
        .is_some_and(|id| id == from || id == to)
}

fn expanded(scope: &mut BTreeSet<String>, values: &Projection, projects: &[(Uuid, Uuid)]) {
    scope.extend(
        values
            .keys()
            .filter(|key| projects.iter().any(|(from, to)| touched(key, *from, *to)))
            .cloned(),
    );
}

pub(super) fn protected(
    conn: &Connection,
    sid: &str,
    current: &Projection,
) -> Result<BTreeSet<String>> {
    let mut scope = BTreeSet::new();
    for frame in frames(conn)? {
        scope.extend(frame.scope);
        expanded(&mut scope, current, &[(frame.intent.from, frame.intent.to)]);
    }
    for hold in holds(conn, sid)? {
        scope.extend(keys(&hold)?);
        expanded(
            &mut scope,
            current,
            &decode::<Vec<(Uuid, Uuid)>>(hold["projects"].clone())?,
        );
    }
    Ok(scope)
}

pub(super) fn prepare(
    conn: &Connection,
    sid: &str,
    remote: &Snapshot,
    live: &Projection,
    baselines: &recurrence::Revisions,
    request: &mut Value,
) -> Result<()> {
    let queue = frames(conn)?;
    let retired = retired(conn)?;
    if remote.database_id.is_none() && !retired.is_empty() {
        let other_server = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sync_baselines WHERE server<>?1
             UNION SELECT 1 FROM sync_pending WHERE server<>?1
             UNION SELECT 1 FROM move_cursors WHERE server<>?1 AND seq>0)",
                [sid],
                |r| r.get::<_, bool>(0),
            )
            .map_err(sql)?;
        if other_server || queue.is_empty() {
            if !remote.records.is_empty()
                || remote.move_seq != 0
                || !remote.retired_task_keys.is_empty()
                || !holds(conn, sid)?.is_empty()
            {
                return Err(bad("Сервер для переноса истории должен быть пустым"));
            }
            if !baselines.is_empty() || retired.iter().any(|key| live.contains_key(key)) {
                return Err(bad(
                    "Несогласованная история для начального заполнения сервера",
                ));
            }
            request["changes"] = json!(
                live.keys()
                    .map(|key| change(key, live, baselines))
                    .collect::<Vec<_>>()
            );
            request["move_v1"] = json!({"kind":"seed","id":Uuid::new_v4(),"retired":retired});
            request.as_object_mut().unwrap().remove("recurrence_bases");
            let mut families = recurrence::Families::default();
            for (key, value) in live {
                families.include(key, value);
            }
            if !families.0.is_empty() {
                request["recurrence_bases"] = json!(
                    families
                        .0
                        .keys()
                        .map(|id| (id, 0))
                        .collect::<BTreeMap<_, _>>()
                );
            }
            return Ok(());
        }
    }
    let Some(frame) = queue.first() else {
        return Ok(());
    };
    for hold in holds(conn, sid)? {
        if !keys(&hold)?.is_disjoint(&frame.scope) {
            return Ok(());
        }
    }
    let baseline_values = recurrence::from_baselines(baselines);
    let mut changed: BTreeSet<_> = frame
        .scope
        .iter()
        .filter(|key| frame.before.get(*key) != baseline_values.get(*key))
        .cloned()
        .collect();
    let mut families = recurrence::Families::default();
    for (key, value) in frame.before.iter().chain(&baseline_values) {
        families.include(key, value);
    }
    let mut recurrence_bases = BTreeMap::new();
    for (id, keys) in families.0 {
        if !keys.is_disjoint(&changed) {
            recurrence_bases.insert(id.clone(), recurrence::baseline_fence(&keys, baselines));
            changed.insert(format!("task:{id}"));
        }
    }
    let fences: BTreeMap<_, _> = frame
        .scope
        .iter()
        .chain(&changed)
        .map(|key| {
            (
                key,
                baselines
                    .get(key)
                    .map(|(revision, _)| *revision)
                    .unwrap_or(0),
            )
        })
        .collect();
    request["changes"] = json!(
        changed
            .iter()
            .map(|key| change(key, &frame.before, baselines))
            .collect::<Vec<_>>()
    );
    request.as_object_mut().unwrap().remove("recurrence_bases");
    if !recurrence_bases.is_empty() {
        request["recurrence_bases"] = json!(recurrence_bases);
    }
    request["move_v1"] = json!({"kind":"move","intent":frame.intent,"members":frame.members,
        "source_order":frame.source_order,"target_order":frame.target_order,"fences":fences});
    Ok(())
}

pub(super) fn admitted(snapshot: &Snapshot) -> BTreeSet<(String, u64)> {
    snapshot
        .applied
        .iter()
        .filter_map(|row| {
            Some((
                format!("{}:{}", row["kind"].as_str()?, row["id"].as_str()?),
                row["revision"].as_u64()?,
            ))
        })
        .collect()
}

fn scoped_records(scope: &BTreeSet<String>, snapshot: &Snapshot) -> Vec<Record> {
    snapshot
        .records
        .iter()
        .filter(|record| scope.contains(&record.key()))
        .cloned()
        .collect()
}

fn projected(
    values: &Projection,
    scope: &BTreeSet<String>,
    replacement: &Projection,
) -> Projection {
    let mut result = values.clone();
    result.retain(|key, _| !scope.contains(key));
    result.extend(replacement.clone());
    result
}

fn evidence(
    conn: &Connection,
    baseline: &Projection,
    remote: &Projection,
    entries: &[JournalEntry],
) -> Result<()> {
    for (index, entry) in entries.iter().enumerate() {
        let Some(from) = entry.from else { continue };
        for member in &entry.members {
            let Some(original) = baseline.get(&task_key(from, *member)) else {
                continue;
            };
            if entries[..index]
                .iter()
                .any(|previous| previous.to == Some(from) && previous.members.contains(member))
            {
                continue;
            }
            let links: Vec<FileLink> = decode(original["file_links"].clone())?;
            if links.is_empty() || project_root(conn, from)?.is_none() {
                continue;
            }
            let mut last_project = from;
            let mut last_links = links;
            for step in &entries[index..] {
                if step.from != Some(last_project) || !step.members.contains(member) {
                    continue;
                }
                let destination = step.to.unwrap();
                let source_root = project_root(conn, last_project)?
                    .ok_or_else(|| bad("Исходная папка недоступна"))?;
                let target_root = project_root(conn, destination)?
                    .ok_or_else(|| bad("Папка назначения недоступна"))?;
                for (i, link) in last_links.iter_mut().enumerate() {
                    let mut matching = step
                        .links
                        .iter()
                        .filter(|proof| proof.task == *member && proof.index == i);
                    let proof = matching
                        .next()
                        .filter(|p| p.from == link.path && matching.next().is_none())
                        .ok_or_else(|| {
                            bad("Не удалось проверить цепочку путей перенесённой задачи")
                        })?;
                    let resolved = source_root.join(&proof.from).canonicalize().ok();
                    let target = target_root.join(&proof.to).canonicalize().ok();
                    if !resolved
                        .as_ref()
                        .is_some_and(|p| p.starts_with(&source_root) && p.starts_with(&target_root))
                        || resolved != target
                    {
                        return Err(bad("Ссылки до и после переноса указывают на разные файлы"));
                    }
                    link.path = proof.to.clone();
                }
                last_project = destination;
            }
            let final_task = remote
                .get(&task_key(last_project, *member))
                .ok_or_else(|| bad("Перенесённая задача недоступна"))?;
            let final_links: Vec<FileLink> = decode(final_task["file_links"].clone())?;
            if final_links.len() != last_links.len()
                || final_links
                    .iter()
                    .zip(&last_links)
                    .any(|(a, b)| a.path != b.path)
            {
                return Err(bad("Ссылки изменились после перемещения"));
            }
        }
    }
    Ok(())
}

fn install(
    conn: &Connection,
    sid: &str,
    live: &Projection,
    scope: &BTreeSet<String>,
    remote: &Projection,
    records: &[Record],
) -> Result<()> {
    let personal = identity(conn, "personal_project_id")?;
    validate_graph(&projected(live, scope, remote), personal)?;
    let changed = scope
        .iter()
        .filter(|key| live.get(*key) != remote.get(*key))
        .cloned()
        .collect();
    write_projection(conn, &changed, remote)?;
    let records: BTreeMap<_, _> = records
        .iter()
        .map(|record| (record.key(), record))
        .collect();
    for key in scope {
        let (kind, id) = key.split_once(':').unwrap();
        record_baseline(conn, sid, kind, id, records.get(key).copied())?;
        clear_record_conflict(conn, sid, kind, id)?;
        if kind == "task" {
            clear_record_conflict(conn, sid, "recurrence", id)?;
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Hold {
    id: Uuid,
    root: Option<Uuid>,
    from: Option<Uuid>,
    to: Option<Uuid>,
    keys: BTreeSet<String>,
    projects: Vec<(Uuid, Uuid)>,
    entries: Vec<JournalEntry>,
    before: Projection,
    queue: Vec<Uuid>,
    cursor: u64,
    retired: Vec<String>,
    reason: String,
}

impl Hold {
    fn value(
        &self,
        conn: &Connection,
        sid: &str,
        live: &Projection,
        snapshot: &Snapshot,
    ) -> Result<Value> {
        let remote = recurrence::from_remote(&snapshot.records);
        let remote_projection = project_scope(&remote, &self.keys);
        let current = project_scope(live, &self.keys);
        let records = scoped_records(&self.keys, snapshot);
        let confirm = evidence(conn, &self.before, &remote, &self.entries).is_err();
        let personal = identity(conn, "personal_project_id")?;
        let blocked =
            validate_graph(&projected(live, &self.keys, &remote_projection), personal).is_err();
        let retry = self.retry(conn, live, &remote).ok();
        let mut row = json!(self);
        row.as_object_mut().unwrap().extend(json!({
            "kind": CONFLICT_KIND, "server_id":sid, "local":current,
            "remote":{"value":remote_projection,"records":records},
            "message":if confirm {"Локальные пути к файлам отличаются или недоступны"} else if blocked {
                "Серверная версия пока несовместима с локальными связанными записями"
            } else {"Перенос пересекается с изменениями задач или порядка"},
            "blocked":blocked, "accept_requires_confirmation":confirm, "retry_allowed":retry.is_some(),
            "retry_reason":retry.is_none().then_some("Безопасный повтор переноса с текущими изменениями недоступен"),
            "queued_moves":self.queue.len(), "detected_at":now()
        }).as_object().unwrap().clone());
        Ok(row)
    }

    fn retry(
        &self,
        conn: &Connection,
        live: &Projection,
        remote: &Projection,
    ) -> Result<(Projection, Frame)> {
        let queue = frames(conn)?;
        let [old] = queue.as_slice() else {
            return Err(bad("Повтор доступен для одного переноса"));
        };
        if self.id != old.intent.id
            || !self.entries.is_empty()
            || project_scope(live, &self.keys) != old.after
        {
            return Err(bad("Затронутые записи изменились после переноса"));
        }
        let mut stage = remote.clone();
        for key in &old.scope {
            let initial = self.before.get(key);
            let edited = old.before.get(key);
            let server = remote.get(key);
            if edited != initial {
                if server != initial && server != edited {
                    return Err(bad("Одна запись изменена локально и на сервере"));
                }
                stage.remove(key);
                if let Some(value) = edited {
                    stage.insert(key.clone(), value.clone());
                }
            }
        }
        let mut intent = old.intent.clone();
        intent.id = Uuid::new_v4();
        intent.at = now();
        intent.links.clear();
        rebase_links(conn, &stage, &mut intent)?;
        let plan = task_move::plan(&stage, &intent)?;
        let personal = identity(conn, "personal_project_id")?;
        let frame = frame(&stage, intent, plan, personal);
        let result = projected(&stage, &frame.scope, &frame.after);
        validate_graph(&result, personal)?;
        Ok((result, frame))
    }
}

fn save_hold(conn: &Connection, sid: &str, mut row: Value, archive: bool) -> Result<()> {
    if archive {
        let ids: BTreeSet<Uuid> = decode(row["queue"].clone())?;
        row["frames"] = json!(
            frames(conn)?
                .into_iter()
                .filter(|frame| ids.contains(&frame.intent.id))
                .collect::<Vec<_>>()
        );
        retain_conflict(conn, &row)?;
        row.as_object_mut().unwrap().remove("frames");
    }
    conn.execute(
        "INSERT INTO sync_conflicts(server,kind,id,json) VALUES(?1,'move',?2,?3)
         ON CONFLICT(server,kind,id) DO UPDATE SET json=excluded.json",
        params![sid, row["id"].as_str(), encode(&row)?],
    )
    .map_err(sql)?;
    Ok(())
}

#[derive(Default)]
struct Incoming {
    keys: BTreeSet<String>,
    projects: Vec<(Uuid, Uuid)>,
    entries: Vec<JournalEntry>,
    previous: Vec<Hold>,
    queued: bool,
}

impl Incoming {
    fn join(mut self, groups: &mut Vec<Self>) {
        let mut i = 0;
        while i < groups.len() {
            if self.keys.is_disjoint(&groups[i].keys) {
                i += 1;
                continue;
            }
            let other = groups.remove(i);
            self.keys.extend(other.keys);
            self.projects.extend(other.projects);
            self.entries.extend(other.entries);
            self.previous.extend(other.previous);
            self.queued |= other.queued;
            i = 0;
        }
        groups.push(self);
    }
}

pub(super) fn receive(conn: &Connection, sid: &str, snapshot: &Snapshot) -> Result<usize> {
    if !snapshot.supports_moves() {
        return Ok(0);
    }
    let accepted = cursor(conn, sid)?;
    if snapshot.move_seq <= accepted {
        return Ok(0);
    }
    if snapshot.moves.first().map(|m| m.seq) != accepted.checked_add(1) {
        return Err(bad("Не получена полная последовательность перемещений"));
    }
    protect(conn)?;
    let queue = frames(conn)?;
    let mut current = export(conn)?;
    let base_values = recurrence::from_baselines(&read_baselines(conn, sid)?);
    let remote = recurrence::from_remote(&snapshot.records);
    let mut groups = Vec::new();
    for row in holds(conn, sid)? {
        let hold: Hold = decode(row)?;
        let mut group = Incoming {
            keys: hold.keys.clone(),
            projects: hold.projects.clone(),
            entries: hold.entries.clone(),
            queued: !hold.queue.is_empty(),
            previous: vec![hold],
        };
        for values in [&current, &base_values, &remote] {
            expanded(&mut group.keys, values, &group.projects);
        }
        group.join(&mut groups);
    }
    for entry in &snapshot.moves {
        let mut group = Incoming {
            keys: entry.keys.iter().cloned().collect(),
            projects: entry.from.zip(entry.to).into_iter().collect(),
            entries: vec![entry.clone()],
            ..Incoming::default()
        };
        for values in [&current, &base_values, &remote] {
            expanded(&mut group.keys, values, &group.projects);
        }
        group.join(&mut groups);
    }
    let mut queued = Incoming {
        keys: queue
            .iter()
            .flat_map(|frame| frame.scope.iter().cloned())
            .collect(),
        projects: queue
            .iter()
            .map(|frame| (frame.intent.from, frame.intent.to))
            .collect(),
        queued: true,
        ..Incoming::default()
    };
    for values in [&current, &base_values, &remote] {
        expanded(&mut queued.keys, values, &queued.projects);
    }
    if groups
        .iter()
        .any(|group| !group.keys.is_disjoint(&queued.keys))
    {
        queued.join(&mut groups);
    }
    let mut received = 0;
    for mut group in groups {
        if !group.entries.iter().any(|entry| entry.seq > accepted) {
            continue;
        }
        group.entries.sort_by_key(|entry| entry.seq);
        group.entries.dedup_by_key(|entry| entry.seq);
        let last = group.entries.last().unwrap();
        let mut baseline = project_scope(&base_values, &group.keys);
        for hold in &group.previous {
            baseline = projected(&baseline, &hold.keys, &hold.before);
        }
        let local = project_scope(&current, &group.keys);
        let target = project_scope(&remote, &group.keys);
        let needs_hold = !group.previous.is_empty()
            || group.queued
            || local != baseline && local != target
            || evidence(conn, &baseline, &remote, &group.entries).is_err()
            || validate_graph(
                &projected(&current, &group.keys, &target),
                identity(conn, "personal_project_id")?,
            )
            .is_err();
        if needs_hold {
            let id = group
                .previous
                .first()
                .map(|hold| hold.id)
                .unwrap_or(last.id);
            let hold = Hold {
                id,
                root: None,
                from: last.from,
                to: last.to,
                before: baseline,
                keys: group.keys,
                projects: group.projects,
                entries: group.entries,
                queue: queue
                    .iter()
                    .filter(|_| group.queued)
                    .map(|frame| frame.intent.id)
                    .collect(),
                cursor: snapshot.move_seq,
                retired: snapshot.retired_task_keys.clone(),
                reason: "incoming_move".into(),
            };
            for replaced in group.previous.iter().filter(|other| other.id != id) {
                clear_record_conflict(conn, sid, CONFLICT_KIND, &replaced.id.to_string())?;
            }
            save_hold(conn, sid, hold.value(conn, sid, &current, snapshot)?, true)?;
        } else {
            received += group
                .keys
                .iter()
                .filter(|key| current.get(*key) != remote.get(*key))
                .count();
            let records = scoped_records(&group.keys, snapshot);
            install(conn, sid, &current, &group.keys, &target, &records)?;
            current = projected(&current, &group.keys, &target);
        }
    }
    if holds(conn, sid)?.is_empty() {
        replace_retired(conn, &snapshot.retired_task_keys, &queue)?;
    }
    set_cursor(conn, sid, snapshot.move_seq)?;
    Ok(received)
}

pub(super) fn conflict_count(conn: &Connection, sid: &str) -> Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM sync_conflicts WHERE server=?1",
        [sid],
        |r| r.get(0),
    )
    .map_err(sql)
}

pub(super) fn check_record_resolution(
    conn: &Connection,
    sid: &str,
    kind: &str,
    id: &str,
) -> Result<()> {
    let key = format!(
        "{}:{id}",
        if kind == recurrence::KIND {
            "task"
        } else {
            kind
        }
    );
    for hold in holds(conn, sid)? {
        if keys(&hold)?.contains(&key) {
            return Err(bad("Сначала разрешите общий конфликт переноса"));
        }
    }
    Ok(())
}

pub(super) fn finish_special(
    conn: &Connection,
    sid: &str,
    pending: &Pending,
    snapshot: &Snapshot,
) -> Result<Option<usize>> {
    let status = snapshot.move_result["status"].as_str();
    if status == Some("stale") {
        if !snapshot.applied.is_empty() {
            return Err(bad("Сервер применил устаревший запрос"));
        }
        return receive(conn, sid, snapshot).map(Some);
    }
    let operation = &pending.request["move_v1"];
    if operation.is_null() {
        if status.is_some() {
            return Err(bad("Неожиданный ответ на обычную синхронизацию"));
        }
        return Ok(None);
    }
    let is_seed = operation["kind"] == "seed";
    let operation_id = if is_seed {
        &operation["id"]
    } else {
        &operation["intent"]["id"]
    };
    if snapshot.move_result["id"] != *operation_id {
        return Err(bad("Получено подтверждение другого перемещения"));
    }
    let id: Uuid = decode(operation_id.clone())?;
    let queue = frames(conn)?;
    if status == Some("conflict") && is_seed {
        return Ok(Some(0));
    }
    if status == Some("conflict") {
        let Some(frame) = queue.first().filter(|frame| frame.intent.id == id) else {
            return Err(bad("Подтверждённое перемещение отсутствует в очереди"));
        };
        let current = export(conn)?;
        let baseline = recurrence::from_baselines(&read_baselines(conn, sid)?);
        let remote = recurrence::from_remote(&snapshot.records);
        let mut scope = BTreeSet::new();
        let projects: Vec<_> = queue
            .iter()
            .map(|frame| (frame.intent.from, frame.intent.to))
            .collect();
        scope.extend(queue.iter().flat_map(|frame| frame.scope.iter().cloned()));
        for values in [&current, &baseline, &remote] {
            expanded(&mut scope, values, &projects);
        }
        let hold = Hold {
            id,
            root: Some(frame.intent.root),
            from: Some(frame.intent.from),
            to: Some(frame.intent.to),
            before: project_scope(&baseline, &scope),
            keys: scope,
            projects,
            entries: vec![],
            queue: queue.iter().map(|frame| frame.intent.id).collect(),
            cursor: snapshot.move_seq,
            retired: snapshot.retired_task_keys.clone(),
            reason: "move_refused".into(),
        };
        save_hold(conn, sid, hold.value(conn, sid, &current, snapshot)?, true)?;
        return Ok(Some(0));
    }
    if status != Some("applied") {
        return Err(bad("Сервер не подтвердил перенос или начальное заполнение"));
    }
    let entry = snapshot
        .moves
        .last()
        .filter(|entry| entry.id == id && snapshot.move_result["seq"] == entry.seq)
        .ok_or_else(|| bad("В подтверждении отсутствует запись перемещения"))?;
    let expected_seq = pending.request["accepted_move_seq"]
        .as_u64()
        .unwrap_or(0)
        .checked_add(1);
    if expected_seq != Some(entry.seq) || entry.seq != snapshot.move_seq {
        return Err(bad("Неожиданная ревизия подтверждения перемещения"));
    }
    let remote = recurrence::from_remote(&snapshot.records);
    let scope: BTreeSet<_> = entry.keys.iter().cloned().collect();
    let records: BTreeMap<_, _> = snapshot
        .records
        .iter()
        .map(|record| (record.key(), record))
        .collect();
    let acknowledged = admitted(snapshot);
    let retired_keys: BTreeSet<_> = snapshot.retired_task_keys.iter().collect();
    let check_record = |key: &String| {
        scope.contains(key)
            && records
                .get(key)
                .is_some_and(|record| acknowledged.contains(&(key.clone(), record.revision)))
    };
    let cleared: BTreeSet<Uuid>;
    if is_seed {
        if remote != pending.captured
            || snapshot.retired_task_keys != decode::<Vec<String>>(operation["retired"].clone())?
            || pending
                .captured
                .keys()
                .chain(retired_keys.iter().copied())
                .any(|key| !check_record(key))
        {
            return Err(bad("Подтверждённый снимок отличается от отправленного"));
        }
        cleared = pending.seed_frames.iter().copied().collect();
        conn.execute(
            "INSERT OR IGNORE INTO move_superseded(server)
             SELECT server FROM sync_baselines WHERE server<>?1
             UNION SELECT server FROM sync_pending WHERE server<>?1
             UNION SELECT server FROM move_cursors WHERE server<>?1",
            [sid],
        )
        .map_err(sql)?;
        if !cleared.is_empty() {
            retain_conflict(
                conn,
                &json!({"kind":CONFLICT_KIND,"id":id,"server_id":sid,"detected_at":now(),
                "reason":"seeded_new_binding","frames":queue.iter().filter(|frame|cleared.contains(&frame.intent.id)).collect::<Vec<_>>()}),
            )?;
        }
    } else {
        let Some(frame) = queue.first().filter(|frame| frame.intent.id == id) else {
            return Err(bad("Подтверждённое перемещение отсутствует в очереди"));
        };
        if entry.from != Some(frame.intent.from)
            || entry.to != Some(frame.intent.to)
            || entry.members != frame.members
            || project_scope(&remote, &frame.scope) != frame.after
            || frame
                .scope
                .iter()
                .filter(|key| frame.before.get(*key) != frame.after.get(*key))
                .any(|key| !check_record(key))
            || frame.members.iter().any(|id| {
                !retired_keys.contains(&task_key(frame.intent.from, *id))
                    || retired_keys.contains(&task_key(frame.intent.to, *id))
            })
        {
            return Err(bad("Подтверждённые записи отличаются от перемещения"));
        }
        cleared = BTreeSet::from([id]);
    }
    for key in &scope {
        let Some((kind, id)) = key.split_once(':') else {
            return Err(bad("Некорректный ключ подтверждения"));
        };
        let record = records.get(key).copied();
        record_baseline(conn, sid, kind, id, record)?;
    }
    for id in &cleared {
        conn.execute("DELETE FROM move_outbox WHERE id=?1", [id.to_string()])
            .map_err(sql)?;
    }
    protect(conn)?;
    replace_retired(
        conn,
        &snapshot.retired_task_keys,
        &queue
            .into_iter()
            .filter(|frame| !cleared.contains(&frame.intent.id))
            .collect::<Vec<_>>(),
    )?;
    set_cursor(conn, sid, entry.seq)?;
    Ok(Some(0))
}

pub(super) fn live_view(live: &Projection, row: &Value) -> Result<Projection> {
    let mut scope = keys(row)?;
    expanded(
        &mut scope,
        live,
        &decode::<Vec<(Uuid, Uuid)>>(row["projects"].clone())?,
    );
    Ok(project_scope(live, &scope))
}

pub(super) fn conflict_hash(row: &Value) -> String {
    hash(json!({"id":row["id"],"server_id":row["server_id"],"cursor":row["cursor"],"queue":row["queue"],
        "local":row["local"],"remote":row["remote"],"blocked":row["blocked"],
        "retry_allowed":row["retry_allowed"],"accept_requires_confirmation":row["accept_requires_confirmation"]})
        .to_string().as_bytes())
}

fn saved_hold(conn: &Connection, sid: &str, id: &str) -> Result<Option<Value>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT json FROM sync_conflicts WHERE server=?1 AND kind='move' AND id=?2",
            params![sid, id],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    raw.as_deref().map(parse).transpose()
}

pub(super) fn refresh(conn: &Connection, sid: &str, id: &str, snapshot: &Snapshot) -> Result<bool> {
    check_upgrade(conn, snapshot)?;
    let mut old = saved_hold(conn, sid, id)?.ok_or_else(|| bad("Конфликт переноса изменился"))?;
    let live = export(conn)?;
    old["local"] = json!(live_view(&live, &old)?);
    let old_hash = conflict_hash(&old);
    let received = receive(conn, sid, snapshot)?;
    let Some(saved) = saved_hold(conn, sid, id)? else {
        return Ok(true);
    };
    let live = if received > 0 { export(conn)? } else { live };
    let mut hold: Hold = decode(saved)?;
    let remote = recurrence::from_remote(&snapshot.records);
    for values in [&live, &remote] {
        expanded(&mut hold.keys, values, &hold.projects);
    }
    hold.retired = snapshot.retired_task_keys.clone();
    let row = hold.value(conn, sid, &live, snapshot)?;
    let changed = conflict_hash(&row) != old_hash;
    save_hold(conn, sid, row, changed)?;
    Ok(changed)
}

pub(super) fn resolve(
    conn: &Connection,
    sid: &str,
    id: &str,
    expected_local: &str,
    choice: &str,
    confirm: bool,
    mut row: Value,
) -> Result<()> {
    let live = export(conn)?;
    row["local"] = json!(live_view(&live, &row)?);
    if conflict_hash(&row) != expected_local {
        return Err(bad("Конфликт переноса изменился. Обновите варианты"));
    }
    let hold: Hold = decode(row.clone())?;
    let remote: Projection = decode(row["remote"]["value"].clone())?;
    let records: Vec<Record> = decode(row["remote"]["records"].clone())?;
    let queue = frames(conn)?;
    let abandoned: Vec<_> = queue
        .iter()
        .filter(|frame| hold.queue.contains(&frame.intent.id))
        .collect();
    if abandoned
        .iter()
        .map(|frame| frame.intent.id)
        .ne(hold.queue.iter().copied())
    {
        return Err(bad("Очередь перемещений изменилась"));
    }
    let retry = match choice {
        "server" => {
            let proof_failed = evidence(conn, &hold.before, &remote, &hold.entries).is_err();
            if row["blocked"] == true
                || !confirm && (row["accept_requires_confirmation"] == true || proof_failed)
            {
                return Err(bad("Подтвердите принятие серверной версии со ссылками"));
            }
            None
        }
        "local" => Some(hold.retry(conn, &live, &projected(&live, &hold.keys, &remote))?),
        _ => return Err(ApiError::field("choice", "Выберите версию переноса")),
    };
    row["frames"] = json!(abandoned);
    row["choice"] = json!(choice);
    row["resolved_at"] = json!(now());
    retain_conflict(conn, &row)?;
    install(conn, sid, &live, &hold.keys, &remote, &records)?;
    for id in &hold.queue {
        conn.execute("DELETE FROM move_outbox WHERE id=?1", [id.to_string()])
            .map_err(sql)?;
    }
    let retained = queue
        .into_iter()
        .filter(|frame| !hold.queue.contains(&frame.intent.id))
        .collect::<Vec<_>>();
    replace_retired(conn, &hold.retired, &retained)?;
    if let Some((result, frame)) = retry {
        let installed = export(conn)?;
        let changed = installed
            .keys()
            .chain(result.keys())
            .filter(|key| installed.get(*key) != result.get(*key))
            .cloned()
            .collect();
        write_projection(conn, &changed, &result)?;
        validate_graph(&export(conn)?, identity(conn, "personal_project_id")?)?;
        retire(conn, &frame)?;
        append(conn, &frame)?;
    }
    clear_record_conflict(conn, sid, CONFLICT_KIND, id)?;
    Ok(())
}

#[cfg(test)]
pub fn accepted_cursor(root: &Path, expected: &str, server: Uuid) -> Result<u64> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    cursor(&conn, &server.to_string())
}

pub fn cursor_for_fetch(root: &Path, expected: &str, server: Uuid) -> Result<Option<u64>> {
    let _guard = database::installation_lock(root)?;
    context(root, expected)?;
    let (conn, _) = database::selected(root)?;
    super::schema(&conn)?;
    let sid = server.to_string();
    let pending = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_pending WHERE server=?1)",
            [&sid],
            |r| r.get::<_, bool>(0),
        )
        .map_err(sql)?;
    if pending {
        return Ok(None);
    }
    Ok(Some(cursor(&conn, &sid)?))
}

pub(super) fn seed_frames(conn: &Connection) -> Result<Vec<Uuid>> {
    Ok(frames(conn)?
        .into_iter()
        .map(|frame| frame.intent.id)
        .collect())
}
