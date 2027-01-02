use super::*;
use tempfile::TempDir;
struct Fixture {
    dir: TempDir,
    store: Store,
    context: String,
    server: Uuid,
    db: Uuid,
    personal: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let info = store.request("database.get", json!({})).unwrap();
        let projects = store.request("projects.list", json!({})).unwrap();
        Self {
            context: info["context"].as_str().unwrap().into(),
            db: serde_json::from_value(info["database_id"].clone()).unwrap(),
            personal: serde_json::from_value(projects["personal_project_id"].clone()).unwrap(),
            dir,
            store,
            server: Uuid::new_v4(),
        }
    }
    fn empty(&self) -> Snapshot {
        Snapshot {
            server_id: self.server,
            database_id: None,
            personal_project_id: None,
            revision: 0,
            records: vec![],
            capabilities: json!({"recurrence_fence_v1":true}),
            ..Snapshot::default()
        }
    }
    fn snapshot(&self) -> Snapshot {
        let (conn, _) = database::selected(self.dir.path()).unwrap();
        let rows = export(&conn).unwrap();
        Snapshot {
            server_id: self.server,
            database_id: Some(self.db),
            personal_project_id: Some(self.personal),
            revision: rows.len() as u64,
            records: rows
                .into_iter()
                .enumerate()
                .map(|(i, (key, value))| {
                    let (kind, id) = key.split_once(':').unwrap();
                    Record {
                        kind: kind.into(),
                        id: id.into(),
                        revision: i as u64 + 1,
                        value,
                        deleted: false,
                    }
                })
                .collect(),
            capabilities: json!({"recurrence_fence_v1":true}),
            ..Snapshot::default()
        }
    }
    fn baseline(&self) -> Snapshot {
        let pending = prepare(self.dir.path(), &self.context, &self.empty()).unwrap();
        let snapshot = self.snapshot();
        finish(self.dir.path(), &self.context, &pending, &snapshot).unwrap();
        snapshot
    }
    fn task(&self, project: Uuid, title: &str) -> TaskView {
        decode(
            self.store
                .request(
                    "tasks.create",
                    json!({"project_id":project,"title":title,"request_id":Uuid::new_v4()}),
                )
                .unwrap(),
        )
        .unwrap()
    }
    fn series(&self, extensions: Value) -> TaskView {
        decode(
            self.store
                .request(
                    "tasks.create",
                    json!({
                        "project_id":self.personal,"title":"Повтор","request_id":Uuid::new_v4(),
                        "extensions":extensions
                    }),
                )
                .unwrap(),
        )
        .unwrap()
    }
    fn update(&self, view: &TaskView, patch: Value) -> TaskView {
        decode(self.store.request("tasks.update",json!({"project_id":view.task.project_id,"task_id":view.task.id,"expected_etag":view.etag,"request_id":Uuid::new_v4(),"patch":patch})).unwrap()).unwrap()
    }
    fn project(&self) -> Uuid {
        let path = self.dir.path().join("project");
        fs::create_dir(&path).unwrap();
        let result = self
            .store
            .request(
                "projects.connect",
                json!({"path":path,"request_id":Uuid::new_v4()}),
            )
            .unwrap();
        serde_json::from_value(result["project_id"].clone()).unwrap()
    }
}
fn move_input(view: &TaskView, target: Uuid) -> Value {
    json!({"request_id":Uuid::new_v4(),"project_id":view.task.project_id,
        "task_id":view.task.id,"target_project_id":target,"expected_etag":view.etag})
}

fn move_capability(snapshot: &mut Snapshot) {
    snapshot.capabilities["task_move_v1"] = json!(true);
}

fn move_ack(before: &Snapshot, mut after: Snapshot, pending: &Pending) -> Snapshot {
    use pts_domain::task_move::{Intent, plan, task_key};
    let operation = &pending.request["move_v1"];
    let intent: Intent = decode(operation["intent"].clone()).unwrap();
    let mut values = recurrence::from_remote(&before.records);
    for change in pending.request["changes"].as_array().unwrap() {
        values.insert(
            format!(
                "{}:{}",
                change["kind"].as_str().unwrap(),
                change["id"].as_str().unwrap()
            ),
            change["value"].clone(),
        );
    }
    let plan = plan(&values, &intent).unwrap();
    let seq = before.move_seq + 1;
    let mut result = BTreeMap::new();
    let mut revision = before.revision;
    for old in &before.records {
        result.insert(old.key(), old.clone());
    }
    for record in after.records {
        if result
            .get(&record.key())
            .is_some_and(|old| old.value == record.value)
        {
            continue;
        }
        revision += 1;
        let record = Record { revision, ..record };
        result.insert(record.key(), record);
    }
    let mut retired: BTreeSet<_> = before.retired_task_keys.iter().cloned().collect();
    for member in &plan.members {
        let key = task_key(intent.from, *member);
        retired.insert(key.clone());
        retired.remove(&task_key(intent.to, *member));
        revision += 1;
        result.insert(
            key,
            Record {
                kind: "task".into(),
                id: format!("{}/{}", intent.from, member),
                value: Value::Null,
                deleted: true,
                revision,
            },
        );
    }
    after.records = result.into_values().collect();
    after.applied = after
        .records
        .iter()
        .filter(|record| record.revision > before.revision)
        .map(|r| json!({"kind":r.kind,"id":r.id,"revision":r.revision}))
        .collect();
    after.revision = revision;
    after.retired_task_keys = retired.into_iter().collect();
    after.move_seq = seq;
    after.move_result = json!({"status":"applied","id":intent.id,"seq":seq});
    let mut keys: BTreeSet<_> = plan.scope.into_iter().collect();
    keys.extend([
        format!("project:{}", intent.from),
        format!("project:{}", intent.to),
    ]);
    after.moves = vec![JournalEntry {
        seq,
        id: intent.id,
        keys: keys.into_iter().collect(),
        from: Some(intent.from),
        to: Some(intent.to),
        members: plan.members,
        links: plan.links,
    }];
    move_capability(&mut after);
    after
}

#[test]
fn conflict_archive_cursor_keeps_page_boundary_after_an_insert() {
    let f = Fixture::new();
    let insert = |id: i32| {
        let (conn, _) = database::selected(f.dir.path()).unwrap();
        schema(&conn).unwrap();
        conn.execute(
            "INSERT INTO sync_conflict_history(id,json) VALUES(?1,'{}')",
            [id.to_string()],
        )
        .unwrap();
    };
    for id in 1..=12 {
        insert(id);
    }
    let first = conflict_archive_page(f.dir.path(), &f.context, None).unwrap();
    assert_eq!(first["archive"].as_array().unwrap().len(), 10);
    assert_eq!(first["archive"][0]["archive_id"], "12");
    insert(13);
    let cursor = first["next_archive"].as_str().unwrap().parse().unwrap();
    let next = conflict_archive_page(f.dir.path(), &f.context, Some(cursor)).unwrap();
    assert_eq!(
        next["archive"],
        json!([{"archive_id":"2"},{"archive_id":"1"}])
    );
    assert!(next["next_archive"].is_null());
}

#[test]
fn instruction_modules_offline_authoring_refuses_an_incapable_server() {
    let f = Fixture::new();
    let initial = f.store.request("instructions.v2.get", json!({})).unwrap();
    f.store
        .request(
            "instructions.v2.save",
            json!({
                "expected_etag":initial["etag"],"request_id":Uuid::new_v4(),"value":initial["value"]
            }),
        )
        .unwrap();
    let mut server = f.empty();
    assert!(prepare(f.dir.path(), &f.context, &server).is_err());
    let (conn, _) = database::selected(f.dir.path()).unwrap();
    assert!(instructions::active(&conn).unwrap());
    let pending_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sync_pending')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if pending_table {
        let count: i64 = conn
            .query_row("SELECT count(*) FROM sync_pending", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    server.capabilities["instruction_modules_v1"] = json!(true);
    let pending = prepare(f.dir.path(), &f.context, &server).unwrap();
    assert_eq!(pending.request["requires_instruction_modules"], true);
    assert!(
        pending.request["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["value"]["format"] == "modules/1")
    );
}

#[test]
fn instruction_modules_held_conflict_activates_format_without_overwriting_local_text() {
    let f = Fixture::new();
    let legacy = f.store.request("instructions.get", json!({})).unwrap();
    f.store
        .request(
            "instructions.update",
            json!({"expected_etag":legacy["etag"],
        "request_id":Uuid::new_v4(),"text":"Старый текст"}),
        )
        .unwrap();
    let mut acknowledged = f.baseline();
    acknowledged.capabilities["instruction_modules_v1"] = json!(true);
    let pending = prepare(f.dir.path(), &f.context, &acknowledged).unwrap();
    let legacy = f.store.request("instructions.get", json!({})).unwrap();
    f.store
        .request(
            "instructions.update",
            json!({"expected_etag":legacy["etag"],
        "request_id":Uuid::new_v4(),"text":"Локальный текст"}),
        )
        .unwrap();
    let mut remote = acknowledged;
    remote.requires_instruction_modules = true;
    remote.revision += 1;
    let record = remote
        .records
        .iter_mut()
        .find(|r| r.kind == "template")
        .unwrap();
    record.revision = remote.revision;
    record.value = json!({"format":"modules/1","value":{"scope":"global",
        "book": instruction_modules::InstructionBook::from_legacy(Some("Серверный текст".into()))}});
    let result = finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
    assert_eq!(result["conflicts"], 1);
    let (conn, _) = database::selected(f.dir.path()).unwrap();
    assert!(instructions::active(&conn).unwrap());
    assert_eq!(
        export(&conn).unwrap()["template:global"]["text"],
        "Локальный текст"
    );
    let retained = conflicts(f.dir.path(), &f.context, f.server).unwrap();
    assert_eq!(retained[0]["remote"]["value"]["format"], "modules/1");
}

#[test]
fn instruction_modules_conflict_choices_keep_structured_scope_and_retry_against_remote_revision() {
    for (choice, chosen) in [
        ("local", "Локальный исходник"),
        ("server", "Другой текст\r\n"),
    ] {
        let f = Fixture::new();
        let legacy = f.store.request("instructions.get", json!({})).unwrap();
        f.store
            .request(
                "instructions.update",
                json!({"expected_etag":legacy["etag"],
            "request_id":Uuid::new_v4(),"text":"Локальный исходник"}),
            )
            .unwrap();
        let mut remote = f.baseline();
        remote.capabilities["instruction_modules_v1"] = json!(true);
        let cfg = f.store.request("instructions.v2.get", json!({})).unwrap();
        f.store
            .request(
                "instructions.v2.save",
                json!({"expected_etag":cfg["etag"],
            "request_id":Uuid::new_v4(),"value":cfg["value"]}),
            )
            .unwrap();
        let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
        remote.revision += 1;
        remote.requires_instruction_modules = true;
        let record = remote
            .records
            .iter_mut()
            .find(|r| r.kind == "template")
            .unwrap();
        record.revision = remote.revision;
        record.value = json!({"text":"Другой текст\r\n"});
        remote.conflicts = vec![json!({"kind":"template","id":"global","reason":"changed"})];
        finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
        let conflict = conflicts(f.dir.path(), &f.context, f.server)
            .unwrap()
            .pop()
            .unwrap();
        resolve_with_confirmation(
            f.dir.path(),
            &f.context,
            f.server,
            "template",
            "global",
            &conflict_hash(&conflict),
            choice,
            false,
        )
        .unwrap();
        assert!(
            conflicts(f.dir.path(), &f.context, f.server)
                .unwrap()
                .is_empty()
        );
        let next = prepare(f.dir.path(), &f.context, &remote).unwrap();
        let update = next.request["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == "template")
            .unwrap();
        assert_eq!(update["base_revision"], remote.revision);
        let doc: TemplateRecord = decode(update["value"].clone()).unwrap();
        let TemplateRecord::Structured {
            value: instruction_modules::InstructionValue::Global { book },
            ..
        } = doc
        else {
            panic!("expected structured book")
        };
        assert_eq!(book.render().unwrap(), chosen);
    }
}

#[test]
fn instruction_modules_floor_restores_without_books_and_move_never_lowers_it() {
    let f = Fixture::new();
    let target = f.project();
    let task = f.task(f.personal, "Перенос");
    let mut snapshot = f.baseline();
    snapshot.capabilities["instruction_modules_v1"] = json!(true);
    snapshot.requires_instruction_modules = true;
    assert!(
        snapshot
            .records
            .iter()
            .all(|record| record.kind != "template")
    );
    let peer = Fixture::new();
    let restored = peer.dir.path().join("modules.sqlite3");
    restore_file(peer.dir.path(), &peer.context, &restored, &snapshot).unwrap();
    let info = peer
        .store
        .request(
            "database.open",
            json!({
                "path":restored,"request_id":Uuid::new_v4(),"expected_database":peer.context
            }),
        )
        .unwrap();
    let context = info["context"].as_str().unwrap();
    let saved: TaskView = decode(
        peer.store
            .request(
                "tasks.get",
                json!({"project_id":f.personal,"task_id":task.task.id}),
            )
            .unwrap(),
    )
    .unwrap();
    peer.store
        .request("tasks.move", move_input(&saved, target))
        .unwrap();
    let (conn, _) = database::selected(peer.dir.path()).unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        3
    );
    drop(conn);
    let mut pristine = f.empty();
    pristine.server_id = Uuid::new_v4();
    pristine.capabilities["instruction_modules_v1"] = json!(true);
    pristine.capabilities["task_move_v1"] = json!(true);
    let pending = prepare(peer.dir.path(), context, &pristine).unwrap();
    assert_eq!(pending.request["requires_instruction_modules"], true);
    pristine
        .capabilities
        .as_object_mut()
        .unwrap()
        .remove("instruction_modules_v1");
    assert!(prepare(peer.dir.path(), context, &pristine).is_err());
}

#[test]
fn instruction_modules_saved_after_pending_legacy_template_are_sent_after_exact_ack() {
    let f = Fixture::new();
    let initial = f.store.request("instructions.get", json!({})).unwrap();
    f.store.request("instructions.update",json!({
        "text":"Ранее сохранённый общий текст","expected_etag":initial["etag"],"request_id":Uuid::new_v4()
    })).unwrap();
    let mut empty = f.empty();
    empty.capabilities["instruction_modules_v1"] = json!(true);
    let pending = prepare(f.dir.path(), &f.context, &empty).unwrap();
    assert_eq!(
        pending.request["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "template")
            .unwrap()["value"]["text"],
        "Ранее сохранённый общий текст"
    );
    let legacy_ack = f.snapshot();
    let cfg = f.store.request("instructions.v2.get", json!({})).unwrap();
    f.store
        .request(
            "instructions.v2.save",
            json!({"value":cfg["value"],"expected_etag":cfg["etag"],
        "request_id":Uuid::new_v4()}),
        )
        .unwrap();
    assert_eq!(
        prepare(f.dir.path(), &f.context, &empty).unwrap().request,
        pending.request
    );
    let outcome = finish(f.dir.path(), &f.context, &pending, &legacy_ack).unwrap();
    assert_eq!(outcome["more_modules"], true);
    assert_eq!(outcome["conflicts"], 0);
    let mut current = legacy_ack;
    current.capabilities["instruction_modules_v1"] = json!(true);
    let next = prepare(f.dir.path(), &f.context, &current).unwrap();
    assert_eq!(next.request["requires_instruction_modules"], true);
    assert!(
        next.request["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["kind"] == "template" && row["value"]["format"] == "modules/1")
    );
}

#[test]
fn task_move_round_trip_preserves_receipt_fifo_and_intermediate_edits() {
    use pts_domain::task_move::task_key;
    let f = Fixture::new();
    let target = f.project();
    let parent = f.task(f.personal, "Старый родитель");
    let root = f.update(
        &f.task(f.personal, "Корень"),
        json!({"parent_task_id":parent.task.id}),
    );
    let child = f.update(
        &f.task(f.personal, "Ребёнок"),
        json!({"parent_task_id":root.task.id}),
    );
    let mut before = f.baseline();
    let input = move_input(&root, target);
    assert!(matches!(
        Store::new(f.dir.path())
            .unwrap()
            .for_caller("test")
            .request("tasks.move", input.clone())
            .unwrap_err()
            .code,
        ErrorCode::AccessDenied
    ));
    let first = f.store.request("tasks.move", input.clone()).unwrap();
    assert_eq!(f.store.request("tasks.move", input).unwrap(), first);
    let first: TaskView = decode(first).unwrap();
    assert_eq!(first.task.id, root.task.id);
    assert_eq!(first.task.parent_task_id, None);
    assert!(matches!(
        prepare(f.dir.path(), &f.context, &before)
            .err()
            .unwrap()
            .code,
        ErrorCode::Conflict
    ));
    move_capability(&mut before);
    let after_first = f.snapshot();
    let raw_child =
        recurrence::from_remote(&after_first.records)[&task_key(target, child.task.id)].clone();
    assert_eq!(raw_child["parent_task_id"], json!(root.task.id));
    assert_eq!(
        accepted_cursor(f.dir.path(), &f.context, f.server).unwrap(),
        0
    );
    let edited = f.update(&first, json!({"title":"Изменено в другом проекте"}));
    let res = f
        .store
        .request("tasks.move", move_input(&edited, f.personal))
        .unwrap();
    assert_eq!(res["task"]["title"], "Изменено в другом проекте");
    let second_view: TaskView = decode(res).unwrap();
    let second_snapshot = f.snapshot();
    let pending_first = prepare(f.dir.path(), &f.context, &before).unwrap();
    assert_eq!(
        pending_first.request["move_v1"]["intent"]["to"],
        json!(target)
    );
    assert_eq!(pending_first.request["changes"], json!([]));
    assert_eq!(
        prepare(f.dir.path(), &f.context, &before).unwrap().request,
        pending_first.request
    );
    let ack_first = move_ack(&before, after_first, &pending_first);
    assert_eq!(
        prepare(f.dir.path(), &f.context, &ack_first)
            .unwrap()
            .request,
        pending_first.request
    );
    assert_eq!(
        cursor_for_fetch(f.dir.path(), &f.context, f.server).unwrap(),
        None
    );
    finish(f.dir.path(), &f.context, &pending_first, &ack_first).unwrap();
    let pending_second = prepare(f.dir.path(), &f.context, &ack_first).unwrap();
    assert_eq!(pending_second.request["accepted_move_seq"], 1);
    assert_eq!(
        pending_second.request["move_v1"]["intent"]["to"],
        json!(f.personal)
    );
    assert_eq!(
        pending_second.request["changes"][0]["value"]["title"],
        "Изменено в другом проекте"
    );
    let ack_second = move_ack(&ack_first, second_snapshot, &pending_second);
    finish(f.dir.path(), &f.context, &pending_second, &ack_second).unwrap();
    assert_eq!(
        accepted_cursor(f.dir.path(), &f.context, f.server).unwrap(),
        2
    );
    let conn = database::selected(f.dir.path()).unwrap().0;
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        2
    );
    let saved: TaskView = decode(
        f.store
            .request(
                "tasks.get",
                json!({"project_id":f.personal,"task_id":root.task.id}),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(second_view.etag, saved.etag);
    assert_eq!(
        ack_second.retired_task_keys,
        vec![
            task_key(target, root.task.id),
            task_key(target, child.task.id)
        ]
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
    );
}

#[test]
fn task_move_runs_after_an_existing_ordinary_receipt() {
    let f = Fixture::new();
    let target = f.project();
    let original = f.task(f.personal, "До изменения");
    let mut baseline = f.baseline();
    move_capability(&mut baseline);
    let edited = f.update(&original, json!({"title":"Обычная правка"}));
    let ordinary = prepare(f.dir.path(), &f.context, &baseline).unwrap();
    assert_eq!(ordinary.request["changes"].as_array().unwrap().len(), 1);
    assert!(ordinary.request["move_v1"].is_null());
    let ordinary_key = format!("task:{}/{}", f.personal, original.task.id);
    let mut accepted = baseline.clone();
    let record = accepted
        .records
        .iter_mut()
        .find(|r| r.key() == ordinary_key)
        .unwrap();
    accepted.revision += 1;
    record.revision = accepted.revision;
    record.value = ordinary.captured[&ordinary_key].clone();
    accepted.applied = vec![json!({"kind":record.kind,"id":record.id,"revision":record.revision})];
    f.store
        .request("tasks.move", move_input(&edited, target))
        .unwrap();
    assert_eq!(
        prepare(f.dir.path(), &f.context, &accepted)
            .unwrap()
            .request,
        ordinary.request
    );
    assert_eq!(
        finish(f.dir.path(), &f.context, &ordinary, &accepted).unwrap()["more_moves"],
        true
    );
    let next = prepare(f.dir.path(), &f.context, &accepted).unwrap();
    assert_eq!(
        next.request["move_v1"]["fences"][&ordinary_key],
        json!(accepted.revision)
    );
    assert_eq!(next.request["changes"], json!([]));
    let ack = move_ack(&accepted, f.snapshot(), &next);
    assert_eq!(
        finish(f.dir.path(), &f.context, &next, &ack).unwrap()["more_moves"],
        false
    );
}

#[test]
fn task_move_receiver_retains_dirty_group_until_server_choice() {
    let f = Fixture::new();
    let target = f.project();
    let root = f.task(f.personal, "Корень");
    let child = f.update(
        &f.task(f.personal, "Ребёнок"),
        json!({"parent_task_id":root.task.id}),
    );
    let mut before = f.baseline();
    move_capability(&mut before);
    let peer = Fixture::new();
    let db_path = peer.dir.path().join("peer.sqlite3");
    restore_file(peer.dir.path(), &peer.context, &db_path, &before).unwrap();
    let opened = peer
        .store
        .request(
            "database.open",
            json!({"path":db_path,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let peer_context = opened["context"].as_str().unwrap();
    let peer_child: TaskView = decode(
        peer.store
            .request(
                "tasks.get",
                json!({
                    "project_id":f.personal,"task_id":child.task.id
                }),
            )
            .unwrap(),
    )
    .unwrap();
    let dirty = peer.update(&peer_child, json!({"title":"Локальный черновик"}));
    f.store
        .request("tasks.move", move_input(&root, target))
        .unwrap();
    let pending = prepare(f.dir.path(), &f.context, &before).unwrap();
    let mut ack = move_ack(&before, f.snapshot(), &pending);
    finish(f.dir.path(), &f.context, &pending, &ack).unwrap();
    ack.applied.clear();
    ack.move_result = Value::Null;
    let peer_pending = prepare(peer.dir.path(), peer_context, &ack).unwrap();
    assert_eq!(peer_pending.request["changes"], json!([]));
    finish(peer.dir.path(), peer_context, &peer_pending, &ack).unwrap();
    let rows = conflicts(peer.dir.path(), peer_context, f.server).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["kind"], "move");
    assert_eq!(rows[0]["queued_moves"], 0);
    assert_eq!(rows[0]["retry_allowed"], false);
    let original: TaskView = decode(
        peer.store
            .request(
                "tasks.get",
                json!({"project_id":f.personal,"task_id":child.task.id}),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(original.etag, dirty.etag);
    let conflict_id = rows[0]["id"].as_str().unwrap();
    assert!(!refresh_conflict(peer.dir.path(), peer_context, &ack, "move", conflict_id).unwrap());
    resolve(
        peer.dir.path(),
        peer_context,
        f.server,
        "move",
        conflict_id,
        &conflict_hash(&rows[0]),
        "server",
    )
    .unwrap();
    let moved: TaskView = decode(
        peer.store
            .request(
                "tasks.get",
                json!({"project_id":target,"task_id":child.task.id}),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(moved.task.title, child.task.title);
    assert!(
        conflicts(peer.dir.path(), peer_context, f.server)
            .unwrap()
            .is_empty()
    );
    assert!(
        conflict_archive(peer.dir.path(), peer_context)
            .unwrap()
            .iter()
            .any(|entry| entry["choice"] == "server")
    );
}

#[test]
fn task_move_links_two_held_groups_and_clears_the_alias() {
    let f = Fixture::new();
    let other_a = f.project();
    let connect = |name| -> Uuid {
        let path = f.dir.path().join(name);
        fs::create_dir(&path).unwrap();
        decode(
            f.store
                .request(
                    "projects.connect",
                    json!({
                        "path":path,"request_id":Uuid::new_v4()
                    }),
                )
                .unwrap()["project_id"]
                .clone(),
        )
        .unwrap()
    };
    let other_b = connect("other-source");
    let target = connect("other-target");
    let first = f.task(f.personal, "Первая ветка");
    let second = f.task(other_b, "Вторая ветка");
    let mut baseline = f.baseline();
    move_capability(&mut baseline);
    let peer = Fixture::new();
    let restored = peer.dir.path().join("peer.sqlite3");
    restore_file(peer.dir.path(), &peer.context, &restored, &baseline).unwrap();
    let opened = peer
        .store
        .request(
            "database.open",
            json!({
                "path":restored,"request_id":Uuid::new_v4()
            }),
        )
        .unwrap();
    let context = opened["context"].as_str().unwrap();
    for view in [&first, &second] {
        let local: TaskView = decode(
            peer.store
                .request(
                    "tasks.get",
                    json!({
                        "project_id":view.task.project_id,"task_id":view.task.id
                    }),
                )
                .unwrap(),
        )
        .unwrap();
        peer.update(&local, json!({"title":"Локальный черновик"}));
    }
    let moved_first: TaskView = decode(
        f.store
            .request("tasks.move", move_input(&first, other_a))
            .unwrap(),
    )
    .unwrap();
    let one = prepare(f.dir.path(), &f.context, &baseline).unwrap();
    let ack_one = move_ack(&baseline, f.snapshot(), &one);
    finish(f.dir.path(), &f.context, &one, &ack_one).unwrap();
    f.store
        .request("tasks.move", move_input(&second, target))
        .unwrap();
    let two = prepare(f.dir.path(), &f.context, &ack_one).unwrap();
    let ack_two = move_ack(&ack_one, f.snapshot(), &two);
    finish(f.dir.path(), &f.context, &two, &ack_two).unwrap();
    let mut unrelated = ack_two.clone();
    unrelated.moves.splice(0..0, ack_one.moves.clone());
    unrelated.applied.clear();
    unrelated.move_result = Value::Null;
    let peer_pending = prepare(peer.dir.path(), context, &unrelated).unwrap();
    finish(peer.dir.path(), context, &peer_pending, &unrelated).unwrap();
    assert_eq!(
        conflicts(peer.dir.path(), context, f.server).unwrap().len(),
        2
    );
    f.store
        .request("tasks.move", move_input(&moved_first, target))
        .unwrap();
    let three = prepare(f.dir.path(), &f.context, &ack_two).unwrap();
    let mut bridge = move_ack(&ack_two, f.snapshot(), &three);
    finish(f.dir.path(), &f.context, &three, &bridge).unwrap();
    bridge.move_result = Value::Null;
    bridge.applied.clear();
    let peer_pending = prepare(peer.dir.path(), context, &bridge).unwrap();
    finish(peer.dir.path(), context, &peer_pending, &bridge).unwrap();
    let groups = conflicts(peer.dir.path(), context, f.server).unwrap();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    let id = group["id"].as_str().unwrap();
    assert_eq!(
        group["local"][format!("task:{}/{}", f.personal, first.task.id)]["title"],
        "Локальный черновик"
    );
    assert_eq!(
        group["local"][format!("task:{other_b}/{}", second.task.id)]["title"],
        "Локальный черновик"
    );
    assert!(!refresh_conflict(peer.dir.path(), context, &bridge, "move", id).unwrap());
    resolve(
        peer.dir.path(),
        context,
        f.server,
        "move",
        id,
        &conflict_hash(group),
        "server",
    )
    .unwrap();
    assert!(
        conflicts(peer.dir.path(), context, f.server)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn task_move_moves_children_of_recurrence_occurrences() {
    let f = Fixture::new();
    let target = f.project();
    let series = f.series(json!({
        "pts.recurrence":{"kind":"weekdays","weekdays":[1,5],"start_on":"2024-01-01","timezone":"UTC"}
    }));
    let original = f.update(&series, json!({"status":"done","outcome":"Сделано"}));
    let snapshot = f.snapshot();
    let occurrence = snapshot
        .records
        .iter()
        .find(|r| {
            r.value["extensions"][RECURRENCE_OCCURRENCE_KEY]["series_id"] == json!(series.task.id)
        })
        .unwrap()
        .value
        .clone();
    let child = f.task(f.personal, "Подзадача истории");
    let patch = json!({"project_id":f.personal,"task_id":child.task.id,"expected_etag":child.etag,
        "request_id":Uuid::new_v4(),"patch":{"parent_task_id":occurrence["id"]}});
    assert!(f.store.request("tasks.update", patch).is_err());
    let mut records = recurrence::from_remote(&f.snapshot().records);
    let id = format!("task:{}/{}", f.personal, child.task.id);
    records.get_mut(&id).unwrap()["parent_task_id"] = occurrence["id"].clone();
    let intent = pts_domain::task_move::Intent {
        id: Uuid::new_v4(),
        from: f.personal,
        to: target,
        root: original.task.id,
        at: now(),
        links: BTreeMap::new(),
    };
    let plan = pts_domain::task_move::plan(&records, &intent).unwrap();
    let moved_child = &plan.after[&format!("task:{target}/{}", child.task.id)];
    let moved_occurrence =
        &plan.after[&format!("task:{target}/{}", occurrence["id"].as_str().unwrap())];
    assert_eq!(moved_child["parent_task_id"], occurrence["id"]);
    assert_eq!(moved_occurrence["revision"], occurrence["revision"]);
    assert_eq!(moved_occurrence["updated_at"], occurrence["updated_at"]);
}

#[test]
fn task_move_receiver_requires_confirmation_when_bound_links_cannot_be_proved() {
    let f = Fixture::new();
    let from = f.project();
    let source_root = f.dir.path().join("project");
    let target_root = source_root.join("nested");
    fs::create_dir(&target_root).unwrap();
    fs::write(target_root.join("linked.txt"), "same file").unwrap();
    let target: Uuid = decode(
        f.store
            .request(
                "projects.connect",
                json!({
                    "path":target_root,"request_id":Uuid::new_v4()
                }),
            )
            .unwrap()["project_id"]
            .clone(),
    )
    .unwrap();
    let task = f.update(
        &f.task(from, "Связанный файл"),
        json!({"file_links":[{"path":"nested/linked.txt","label":"Файл"}]}),
    );
    let mut before = f.baseline();
    move_capability(&mut before);
    let peer = Fixture::new();
    let restored = peer.dir.path().join("peer.sqlite3");
    restore_file(peer.dir.path(), &peer.context, &restored, &before).unwrap();
    let opened = peer
        .store
        .request(
            "database.open",
            json!({"path":restored,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let context = opened["context"].as_str().unwrap();
    let peer_db = Connection::open(&restored).unwrap();
    peer_db
        .execute(
            "UPDATE projects SET path=?1 WHERE id=?2",
            params![source_root.to_str().unwrap(), from.to_string()],
        )
        .unwrap();
    drop(peer_db);
    f.store
        .request("tasks.move", move_input(&task, target))
        .unwrap();
    let pending = prepare(f.dir.path(), &f.context, &before).unwrap();
    let mut ack = move_ack(&before, f.snapshot(), &pending);
    finish(f.dir.path(), &f.context, &pending, &ack).unwrap();
    ack.applied.clear();
    ack.move_result = Value::Null;
    let peer_pending = prepare(peer.dir.path(), context, &ack).unwrap();
    finish(peer.dir.path(), context, &peer_pending, &ack).unwrap();
    let rows = conflicts(peer.dir.path(), context, f.server).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["accept_requires_confirmation"], true);
    assert_eq!(rows[0]["retry_allowed"], false);
    let id = rows[0]["id"].as_str().unwrap();
    let hash = conflict_hash(&rows[0]);
    assert!(!refresh_conflict(peer.dir.path(), context, &ack, "move", id).unwrap());
    assert!(
        resolve_with_confirmation(
            peer.dir.path(),
            context,
            f.server,
            "move",
            id,
            &hash,
            "server",
            false
        )
        .is_err()
    );
    assert!(
        peer.store
            .request(
                "tasks.get",
                json!({"project_id":from,"task_id":task.task.id})
            )
            .is_ok()
    );
    resolve_with_confirmation(
        peer.dir.path(),
        context,
        f.server,
        "move",
        id,
        &hash,
        "server",
        true,
    )
    .unwrap();
    let accepted: TaskView = decode(
        peer.store
            .request(
                "tasks.get",
                json!({"project_id":target,"task_id":task.task.id}),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(accepted.task.file_links[0].path, "linked.txt");
    assert!(
        conflict_archive(peer.dir.path(), context)
            .unwrap()
            .iter()
            .any(|entry| {
                entry["choice"] == "server"
                    && entry["local"][format!("task:{from}/{}", task.task.id)]["file_links"][0]
                        ["path"]
                        == "nested/linked.txt"
            })
    );
}

#[test]
fn task_move_rebases_nested_paths_and_refuses_different_files() {
    let f = Fixture::new();
    let source = f.project();
    let source_root = f.dir.path().join("project");
    let target_root = source_root.join("nested");
    fs::create_dir(&target_root).unwrap();
    fs::write(target_root.join("linked.txt"), "same file").unwrap();
    fs::write(source_root.join("linked.txt"), "different file").unwrap();
    let target = decode::<Uuid>(
        f.store
            .request(
                "projects.connect",
                json!({
                    "path":target_root,"request_id":Uuid::new_v4()
                }),
            )
            .unwrap()["project_id"]
            .clone(),
    )
    .unwrap();
    let unsafe_task = f.update(
        &f.task(source, "Другая ссылка"),
        json!({"file_links":[{"path":"linked.txt","label":"Файл"}]}),
    );
    assert!(
        f.store
            .request("tasks.move", move_input(&unsafe_task, target))
            .is_err()
    );
    let safe_task = f.update(
        &f.task(source, "Та же ссылка"),
        json!({"file_links":[{"path":"nested/linked.txt","label":"Файл"}]}),
    );
    let moved: TaskView = decode(
        f.store
            .request("tasks.move", move_input(&safe_task, target))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(moved.task.file_links[0].path, "linked.txt");
    assert_eq!(moved.task.file_links[0].label, "Файл");
}

#[test]
fn task_move_seed_keeps_retirement_and_refuses_unrelated_nonempty_binding() {
    use pts_domain::task_move::task_key;
    let f = Fixture::new();
    let target = f.project();
    let task = f.task(f.personal, "Перенести");
    let mut original = f.baseline();
    move_capability(&mut original);
    f.store
        .request("tasks.move", move_input(&task, target))
        .unwrap();
    let old_pending = prepare(f.dir.path(), &f.context, &original).unwrap();
    let newer = Uuid::new_v4();
    let mut unrelated = original.clone();
    unrelated.server_id = newer;
    assert!(prepare(f.dir.path(), &f.context, &unrelated).is_err());
    let mut empty = f.empty();
    empty.server_id = newer;
    move_capability(&mut empty);
    let seed = prepare(f.dir.path(), &f.context, &empty).unwrap();
    let prior = task_key(f.personal, task.task.id);
    assert_eq!(seed.request["move_v1"]["retired"], json!([prior]));
    assert_eq!(seed.request["move_v1"]["kind"], "seed");
    assert_ne!(
        seed.request["request_id"],
        old_pending.request["request_id"]
    );
    assert!(
        seed.request["changes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|change| change["base_revision"] == 0)
    );
    let mut ack = f.snapshot();
    ack.server_id = newer;
    ack.revision += 1;
    ack.records.push(Record {
        kind: "task".into(),
        id: prior.strip_prefix("task:").unwrap().into(),
        value: Value::Null,
        deleted: true,
        revision: ack.revision,
    });
    ack.applied = ack
        .records
        .iter()
        .map(|r| json!({"kind":r.kind,"id":r.id,"revision":r.revision}))
        .collect();
    ack.move_seq = 1;
    let id = decode(seed.request["move_v1"]["id"].clone()).unwrap();
    ack.moves = vec![JournalEntry {
        seq: 1,
        id,
        keys: ack.records.iter().map(Record::key).collect(),
        from: None,
        to: None,
        members: vec![],
        links: vec![],
    }];
    ack.retired_task_keys = vec![prior];
    ack.move_result = json!({"status":"applied","id":id,"seq":1});
    move_capability(&mut ack);
    finish(f.dir.path(), &f.context, &seed, &ack).unwrap();
    assert_eq!(accepted_cursor(f.dir.path(), &f.context, newer).unwrap(), 1);
    assert!(prepare(f.dir.path(), &f.context, &original).is_err());
    let next = prepare(f.dir.path(), &f.context, &ack).unwrap();
    assert!(next.request["move_v1"].is_null());
    assert_eq!(next.request["changes"], json!([]));
    assert!(
        conflict_archive(f.dir.path(), &f.context)
            .unwrap()
            .iter()
            .any(|entry| entry["reason"] == "seeded_new_binding")
    );
}

#[test]
fn recurring_series_and_occurrence_survive_sync_restore() {
    let f = Fixture::new();
    let initial = f.baseline();
    let mut extensions = json!({
        "pts.recurrence":{"kind":"weekdays","weekdays":[1,5],"start_on":"2024-01-01","timezone":"UTC"},
        "app.opaque":""
    });
    let opaque = "x".repeat(16_384 - serde_json::to_vec(&extensions).unwrap().len());
    extensions["app.opaque"] = json!(opaque);
    assert_eq!(serde_json::to_vec(&extensions).unwrap().len(), 16_384);
    let series = f.series(extensions);
    let updated = f.update(&series, json!({"status":"done","outcome":"Сделано"}));
    let pending = prepare(f.dir.path(), &f.context, &initial).unwrap();
    let changes = pending.request["changes"].as_array().unwrap();
    assert_eq!(
        changes
            .iter()
            .filter(|change| change["kind"] == "task")
            .count(),
        2
    );

    let snapshot = f.snapshot();
    let restored = f.dir.path().join("recurring-sync.sqlite3");
    restore_file(f.dir.path(), &f.context, &restored, &snapshot).unwrap();
    let conn = Connection::open(restored).unwrap();
    let records = export(&conn).unwrap();
    let original = &records[&format!("task:{}/{}", f.personal, updated.task.id)];
    assert_eq!(original["status"], "todo");
    assert_eq!(original["planned_on"], json!(updated.task.planned_on));
    let history = records
        .values()
        .find(|value| value["extensions"].get(RECURRENCE_OCCURRENCE_KEY).is_some())
        .unwrap();
    assert_eq!(
        history["extensions"][RECURRENCE_OCCURRENCE_KEY]["series_id"],
        json!(series.task.id)
    );
    assert_eq!(history["outcome"], "Сделано");
    assert_eq!(history["extensions"]["app.opaque"], opaque);
    assert!(serde_json::to_vec(&history["extensions"]).unwrap().len() > 16_384);
}

fn daily_series(f: &Fixture) -> TaskView {
    f.series(json!({"pts.recurrence":{"kind":"interval","every_days":1,"start_on":"2024-01-01","timezone":"UTC"}}))
}

#[test]
fn refused_inserts_retain_live_drafts_and_only_remove_validated_dependencies() {
    let f = Fixture::new();
    let remote = f.baseline();
    let parent = f.task(f.personal, "Draft parent");
    let child = f.task(f.personal, "Draft child");
    f.update(&child, json!({"parent_task_id":parent.task.id}));
    let keep = f.task(f.personal, "Submitted draft");
    let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    f.update(&keep, json!({"title":"Edited during POST"}));
    let mut receipt = remote.clone();
    receipt.conflicts = pending.request["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            json!({
                "kind":change["kind"],"id":change["id"],"incoming":change["value"],
                "base_revision":change["base_revision"],"current":null,"reason":"dependent_records"
            })
        })
        .collect();
    let path = f.dir.path();
    let context = &f.context;
    assert_eq!(
        prepare(path, context, &remote).unwrap().request,
        pending.request
    );
    assert_eq!(
        finish(path, context, &pending, &receipt).unwrap()["conflicts"],
        3
    );

    let id = |task: &TaskView| format!("{}/{}", f.personal, task.task.id);
    let rows = conflicts(path, context, f.server).unwrap();
    let row = |task: &TaskView| rows.iter().find(|row| row["id"] == id(task)).unwrap();
    assert!(rows.iter().all(|row| row["remote"].is_null()));
    assert_eq!(row(&keep)["captured"]["title"], "Submitted draft");
    assert_eq!(row(&keep)["local"]["title"], "Edited during POST");
    let (conn, _) = database::selected(path).unwrap();
    assert_eq!(
        read_baselines(&conn, &f.server.to_string()).unwrap().len(),
        remote.records.len()
    );
    drop(conn);

    let waiting = prepare(path, context, &remote).unwrap();
    assert_ne!(waiting.request["request_id"], pending.request["request_id"]);
    assert_eq!(waiting.request["changes"], json!([]));
    assert!(refresh_conflict(path, context, &remote, "task", &id(&keep)).is_err());
    finish(path, context, &waiting, &remote).unwrap();
    assert_eq!(conflict_archive(path, context).unwrap().len(), 3);

    let choose = |task: &TaskView, choice| {
        resolve(
            path,
            context,
            f.server,
            "task",
            &id(task),
            &conflict_hash(row(task)),
            choice,
        )
    };
    assert!(choose(&parent, "server").is_err());
    assert_eq!(conflicts(path, context, f.server).unwrap().len(), 3);
    choose(&child, "server").unwrap();
    choose(&parent, "server").unwrap();
    choose(&keep, "local").unwrap();
    assert!(conflicts(path, context, f.server).unwrap().is_empty());
    let next = prepare(path, context, &remote).unwrap();
    let changes = next.request["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["id"], id(&keep));
    assert_eq!(changes[0]["base_revision"], 0);
    assert_eq!(changes[0]["value"]["title"], "Edited during POST");
}

#[test]
fn refused_capture_is_archived_when_new_local_version_matches_remote() {
    let f = Fixture::new();
    let task = f.task(f.personal, "Initial");
    let remote = f.baseline();
    let submitted = f.update(&task, json!({"title":"Submitted"}));
    let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    f.update(&submitted, json!({"title":"Latest"}));
    let mut receipt = f.snapshot();
    let record = receipt
        .records
        .iter()
        .find(|row| row.kind == "task")
        .unwrap();
    receipt.conflicts.push(json!({
        "kind":record.kind, "id":record.id, "reason":"dependent_records"
    }));
    let result = finish(f.dir.path(), &f.context, &pending, &receipt).unwrap();
    assert_eq!(result["conflicts"], 0);
    let archive = conflict_archive(f.dir.path(), &f.context).unwrap();
    assert_eq!(archive.len(), 1);
    assert_eq!(archive[0]["captured"]["title"], "Submitted");
    assert_eq!(archive[0]["local"]["title"], "Latest");
    assert_eq!(archive[0]["remote"]["value"]["title"], "Latest");
    let next = prepare(f.dir.path(), &f.context, &receipt).unwrap();
    assert_ne!(next.request["request_id"], pending.request["request_id"]);
    assert_eq!(next.request["changes"], json!([]));
}

#[test]
fn remote_creation_refreshes_an_absent_conflict_and_invalidates_the_old_choice() {
    let f = Fixture::new();
    let mut remote = f.baseline();
    let task = f.task(f.personal, "Local draft");
    let path = f.dir.path();
    let context = &f.context;
    let pending = prepare(path, context, &remote).unwrap();
    let id = format!("{}/{}", f.personal, task.task.id);
    remote
        .conflicts
        .push(json!({"kind":"task","id":id,"reason":"dependent_records"}));
    finish(path, context, &pending, &remote).unwrap();
    let absent = conflicts(path, context, f.server).unwrap().pop().unwrap();
    assert!(absent["remote"].is_null());
    assert!(!refresh_conflict(path, context, &remote, "task", &id).unwrap());

    remote.revision += 1;
    let mut value = pending.captured[&format!("task:{id}")].clone();
    value["title"] = json!("Created remotely");
    remote.records.push(Record {
        kind: "task".into(),
        id: id.clone(),
        revision: remote.revision,
        value,
        deleted: false,
    });
    assert!(refresh_conflict(path, context, &remote, "task", &id).unwrap());
    assert!(
        resolve(
            path,
            context,
            f.server,
            "task",
            &id,
            &conflict_hash(&absent),
            "server"
        )
        .is_err()
    );
    let fresh = conflicts(path, context, f.server).unwrap().pop().unwrap();
    assert_eq!(fresh["remote"]["value"]["title"], "Created remotely");
    assert_eq!(fresh["captured"]["title"], "Local draft");
    resolve(
        path,
        context,
        f.server,
        "task",
        &id,
        &conflict_hash(&fresh),
        "server",
    )
    .unwrap();
}

#[test]
fn recurrence_receipt_keeps_local_master_edit_made_during_post() {
    let f = Fixture::new();
    let series = daily_series(&f);
    let initial = f.baseline();
    let advanced = f.update(
        &series,
        json!({"status":"done","outcome":"Offline outcome"}),
    );
    let pending = prepare(f.dir.path(), &f.context, &initial).unwrap();
    let receipt = f.snapshot();
    f.update(&advanced, json!({"title":"Edited during POST"}));
    assert_eq!(
        prepare(f.dir.path(), &f.context, &initial).unwrap().request,
        pending.request
    );
    let result = finish(f.dir.path(), &f.context, &pending, &receipt).unwrap();
    assert_eq!(result["conflicts"], 0);
    let next = prepare(f.dir.path(), &f.context, &receipt).unwrap();
    let id = format!("{}/{}", f.personal, series.task.id);
    let expected_fence = receipt
        .records
        .iter()
        .filter(|r| r.kind == "task")
        .map(|r| r.revision)
        .max()
        .unwrap();
    assert_eq!(next.request["recurrence_bases"][&id], expected_fence);
    let changes = next.request["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["value"]["title"], "Edited during POST");
}

#[test]
fn rejected_recurrence_insert_stays_held_until_fresh_group_choice() {
    let f = Fixture::new();
    let series = daily_series(&f);
    let mut remote = f.baseline();
    f.update(
        &series,
        json!({"status":"done","outcome":"Unpublished outcome"}),
    );
    let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    let id = format!("{}/{}", f.personal, series.task.id);
    let master = remote.records.iter_mut().find(|r| r.id == id).unwrap();
    remote.revision += 1;
    master.revision = remote.revision;
    master.value["title"] = json!("Renamed remotely");
    remote
        .recurrence_conflicts
        .push(json!({"id":id,"reason":"stale_family"}));
    finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
    remote.recurrence_conflicts.clear();
    let first = conflicts(f.dir.path(), &f.context, f.server)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(first["local"].as_object().unwrap().len(), 2);
    assert_eq!(first["remote"]["value"].as_object().unwrap().len(), 1);
    let paused = prepare(f.dir.path(), &f.context, &remote).unwrap();
    assert_eq!(paused.request["changes"], json!([]));
    finish(f.dir.path(), &f.context, &paused, &remote).unwrap();
    remote.revision += 1;
    let master = remote.records.iter_mut().find(|r| r.id == id).unwrap();
    master.revision = remote.revision;
    master.value["title"] = json!("Renamed again");
    assert!(refresh_conflict(f.dir.path(), &f.context, &remote, recurrence::KIND, &id).unwrap());
    assert!(
        resolve(
            f.dir.path(),
            &f.context,
            f.server,
            recurrence::KIND,
            &id,
            &conflict_hash(&first),
            "server"
        )
        .is_err()
    );
    let fresh = conflicts(f.dir.path(), &f.context, f.server)
        .unwrap()
        .pop()
        .unwrap();
    resolve(
        f.dir.path(),
        &f.context,
        f.server,
        recurrence::KIND,
        &id,
        &conflict_hash(&fresh),
        "server",
    )
    .unwrap();
    assert!(
        conflicts(f.dir.path(), &f.context, f.server)
            .unwrap()
            .is_empty()
    );
    let archived = conflict_archive(f.dir.path(), &f.context).unwrap();
    assert!(archived.iter().any(|entry| {
        entry["resolution"] == "server"
            && entry["local"]
                .as_object()
                .unwrap()
                .values()
                .any(|value| value["outcome"] == "Unpublished outcome")
    }));
    assert_eq!(
        prepare(f.dir.path(), &f.context, &remote).unwrap().request["changes"],
        json!([])
    );
}

#[test]
fn legacy_pending_replays_exact_bytes_and_requires_server_capability() {
    let f = Fixture::new();
    let series = daily_series(&f);
    let remote = f.baseline();
    f.update(&series, json!({"status":"done","outcome":"Legacy outcome"}));
    let mut pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    pending
        .request
        .as_object_mut()
        .unwrap()
        .remove("recurrence_bases");
    let (conn, _) = database::selected(f.dir.path()).unwrap();
    conn.execute(
        "UPDATE sync_pending SET json=?1",
        [encode(&pending).unwrap()],
    )
    .unwrap();
    drop(conn);
    let mut legacy_peer = remote.clone();
    legacy_peer.capabilities = Value::Null;
    assert!(prepare(f.dir.path(), &f.context, &legacy_peer).is_err());
    assert_eq!(
        prepare(f.dir.path(), &f.context, &remote).unwrap().request,
        pending.request
    );
    let mut old_receipt = f.snapshot();
    old_receipt.capabilities = Value::Null;
    assert_eq!(
        finish(f.dir.path(), &f.context, &pending, &old_receipt).unwrap()["conflicts"],
        0
    );
    assert_eq!(
        prepare(f.dir.path(), &f.context, &f.snapshot())
            .unwrap()
            .request["changes"],
        json!([])
    );
}

#[test]
fn recurrence_conflicts_and_archive_remain_readable_above_transport_limit() {
    let f = Fixture::new();
    let series = daily_series(&f);
    let id = format!("{}/{}", f.personal, series.task.id);
    {
        let (conn, _) = database::selected(f.dir.path()).unwrap();
        schema(&conn).unwrap();
        conn.execute(
            "WITH RECURSIVE scopes(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM scopes WHERE x < ?1)
             INSERT INTO instruction_templates SELECT printf('%08x-0000-4000-8000-000000000000',x), '' FROM scopes",
            [MAX_RECORDS as i64],
        ).unwrap();
        assert!(export(&conn).is_err());
        recurrence::save(
            &conn,
            &f.server.to_string(),
            json!({
                "kind":recurrence::KIND,"id":id,"local":{},"remote":{"records":[],"value":{}}
            }),
            None,
        )
        .unwrap();
    }
    assert_eq!(
        conflicts(f.dir.path(), &f.context, f.server).unwrap().len(),
        1
    );
    assert_eq!(conflict_archive(f.dir.path(), &f.context).unwrap().len(), 1);
    assert!(prepare(f.dir.path(), &f.context, &f.empty()).is_err());
}

#[test]
fn sync_keeps_local_edits_made_after_capturing_an_unchanged_or_acknowledged_task() {
    for upload in [false, true] {
        let f = Fixture::new();
        let task = f.task(f.personal, "Initial");
        let mut remote = f.baseline();
        let task = if upload {
            f.update(&task, json!({"title":"In flight"}))
        } else {
            task
        };
        let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
        let changes = pending.request["changes"].as_array().unwrap();
        assert_eq!(changes.len(), usize::from(upload));
        f.update(&task, json!({"title":"Latest local"}));
        let record = remote
            .records
            .iter_mut()
            .find(|r| r.kind == "task")
            .unwrap();
        if upload {
            remote.revision += 1;
            record.revision = remote.revision;
            record.value = changes[0]["value"].clone();
            remote
                .applied
                .push(json!({"kind":record.kind,"id":record.id,"revision":record.revision}));
        }
        let acknowledged_revision = record.revision;
        let reply = finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
        assert_eq!(reply["conflicts"], 0, "upload={upload}");
        assert!(
            conflict_archive(f.dir.path(), &f.context)
                .unwrap()
                .is_empty()
        );
        let next = prepare(f.dir.path(), &f.context, &remote).unwrap();
        let change = &next.request["changes"][0];
        assert_eq!(change["value"]["title"], "Latest local");
        assert_eq!(change["base_revision"], acknowledged_revision);

        remote.revision += 1;
        let record = remote
            .records
            .iter_mut()
            .find(|r| r.kind == "task")
            .unwrap();
        record.value = change["value"].clone();
        record.revision = remote.revision;
        remote.applied =
            vec![json!({"kind":record.kind,"id":record.id,"revision":record.revision})];
        let reply = finish(f.dir.path(), &f.context, &next, &remote).unwrap();
        assert_eq!(reply["conflicts"], 0, "upload={upload}");
        let clean = prepare(f.dir.path(), &f.context, &remote).unwrap();
        assert_eq!(clean.request["changes"], json!([]));
        let live = f
            .store
            .request(
                "tasks.get",
                json!({"project_id":f.personal,"task_id":task.task.id}),
            )
            .unwrap();
        assert_eq!(live["task"]["title"], "Latest local");
    }
}

#[test]
fn pending_replay_local_edit_and_conflict_resolution_are_durable() {
    let f = Fixture::new();
    let task = f.task(f.personal, "Initial");
    let mut remote = f.baseline();
    let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    assert_eq!(
        pending.request,
        prepare(f.dir.path(), &f.context, &remote).unwrap().request
    );
    f.update(&task, json!({"title":"Local while HTTP"}));
    remote.revision += 1;
    let r = remote
        .records
        .iter_mut()
        .find(|r| r.kind == "task")
        .unwrap();
    r.value["title"] = json!("Remote title");
    r.revision = remote.revision;
    finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
    let rows = conflicts(f.dir.path(), &f.context, f.server).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["local"]["title"], "Local while HTTP");
    let local_hash = conflict_hash(&rows[0]);
    remote.revision += 1;
    let record = remote
        .records
        .iter_mut()
        .find(|r| r.kind == "task")
        .unwrap();
    record.revision = remote.revision;
    record.value["title"] = json!("Latest remote title");
    let id = format!("{}/{}", f.personal, task.task.id);
    assert!(refresh_conflict(f.dir.path(), &f.context, &remote, "task", &id).unwrap());
    assert!(!refresh_conflict(f.dir.path(), &f.context, &remote, "task", &id).unwrap());
    let archived = conflicts(f.dir.path(), &f.context, f.server).unwrap();
    assert_eq!(
        archived[0]["remote"]["value"]["title"],
        "Latest remote title"
    );
    assert!(
        resolve(
            f.dir.path(),
            &f.context,
            f.server,
            "task",
            &id,
            &local_hash,
            "server",
        )
        .is_err()
    );
    resolve(
        f.dir.path(),
        &f.context,
        f.server,
        "task",
        &id,
        &conflict_hash(&archived[0]),
        "server",
    )
    .unwrap();
    assert!(
        conflicts(f.dir.path(), &f.context, f.server)
            .unwrap()
            .is_empty()
    );
    let actual = f
        .store
        .request(
            "tasks.get",
            json!({"project_id":f.personal,"task_id":task.task.id}),
        )
        .unwrap();
    assert_eq!(actual["task"]["title"], "Latest remote title");
}
#[test]
fn physical_deletion_removes_dependencies_before_project() {
    let f = Fixture::new();
    let project = f.project();
    f.task(project, "Delete");
    let mut remote = f.baseline();
    let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    {
        let (conn, _) = database::selected(f.dir.path()).unwrap();
        conn.execute(
            "INSERT INTO pending_imports(project_id,reason) VALUES(?1,'test')",
            [project.to_string()],
        )
        .unwrap();
    }
    for r in &mut remote.records {
        if r.id == project.to_string() || r.id.starts_with(&format!("{project}/")) {
            remote.revision += 1;
            r.value = Value::Null;
            r.deleted = true;
            r.revision = remote.revision;
        }
    }
    finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
    let (conn, _) = database::selected(f.dir.path()).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM projects WHERE id=?1",
            [project.to_string()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
#[test]
fn merged_parent_cycle_becomes_resolvable_conflicts_not_stuck_pending() {
    let f = Fixture::new();
    let a = f.task(f.personal, "A");
    let b = f.task(f.personal, "B");
    let mut remote = f.baseline();
    f.update(&a, json!({"parent_task_id":b.task.id}));
    let pending = prepare(f.dir.path(), &f.context, &remote).unwrap();
    remote.revision += 1;
    let r = remote
        .records
        .iter_mut()
        .find(|r| r.id == format!("{}/{}", f.personal, b.task.id))
        .unwrap();
    r.value["parent_task_id"] = json!(a.task.id);
    r.revision = remote.revision;
    remote
        .conflicts
        .push(json!({"kind":"task","id":format!("{}/{}",f.personal,a.task.id)}));
    finish(f.dir.path(), &f.context, &pending, &remote).unwrap();
    let rows = conflicts(f.dir.path(), &f.context, f.server).unwrap();
    assert_eq!(rows.len(), 2);
    for id in [a.task.id, b.task.id] {
        let row = conflicts(f.dir.path(), &f.context, f.server)
            .unwrap()
            .into_iter()
            .find(|r| r["id"] == format!("{}/{}", f.personal, id))
            .unwrap();
        resolve(
            f.dir.path(),
            &f.context,
            f.server,
            "task",
            &format!("{}/{}", f.personal, id),
            &conflict_hash(&row),
            "server",
        )
        .unwrap();
    }
    assert!(
        conflicts(f.dir.path(), &f.context, f.server)
            .unwrap()
            .is_empty()
    );
    let again = prepare(f.dir.path(), &f.context, &remote).unwrap();
    assert_ne!(again.request["request_id"], pending.request["request_id"]);
    assert!(again.request["changes"].as_array().unwrap().is_empty());
}
#[test]
fn restore_preserves_json_and_never_overwrites_existing_file() {
    let f = Fixture::new();
    let project = f.project();
    f.task(project, "Restored");
    let mut snapshot = f.baseline();
    let task = snapshot
        .records
        .iter_mut()
        .find(|r| r.kind == "task")
        .unwrap();
    task.value["extensions"]["test.portable"] = json!("Preserved optional field");
    let target = f.dir.path().join("restored.sqlite3");
    restore_file(f.dir.path(), &f.context, &target, &snapshot).unwrap();
    assert!(restore_file(f.dir.path(), &f.context, &target, &snapshot).is_err());
    let conn = Connection::open(&target).unwrap();
    assert_eq!(identity(&conn, "database_id").unwrap(), f.db);
    assert_eq!(
        conn.query_row(
            "SELECT path FROM projects WHERE id=?1",
            [project.to_string()],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        ""
    );
    assert!(
        export(&conn)
            .unwrap()
            .values()
            .any(|v| v["title"] == "Restored"
                && v["extensions"]["test.portable"] == "Preserved optional field")
    );
}
#[test]
fn portable_idea_flags_preserve_categories_and_reject_invalid_combinations() {
    let f = Fixture::new();
    let task = f.task(f.personal, "Portable idea");
    let mut value = serde_json::to_value(task.task).unwrap();
    value["extensions"] = json!({"pts.idea":true,"custom":"preserved"});
    portable_task(&value).unwrap();
    assert_eq!(value["extensions"]["custom"], "preserved");
    value["extensions"]["ltt.inactive"] = json!(true);
    assert!(portable_task(&value).is_err());
    value["extensions"]["pts.inactive"] = json!(false);
    portable_task(&value).unwrap();
    value["extensions"]["pts.idea"] = json!("true");
    assert!(portable_task(&value).is_err());
}
#[test]
fn portable_validation_preserves_optional_outcome_without_requiring_newer_domain() {
    let f = Fixture::new();
    let task = f.task(f.personal, "Portable");
    let mut value = serde_json::to_value(task.task).unwrap();
    value["outcome"] = json!("Preserved optional field");
    portable_task(&value).unwrap();
    assert_eq!(value["outcome"], "Preserved optional field");
    value["outcome"] = json!(42);
    assert!(portable_task(&value).is_err());
}
#[test]
fn malformed_snapshot_cycle_and_missing_personal_are_rejected() {
    let f = Fixture::new();
    let a = f.task(f.personal, "A");
    let b = f.task(f.personal, "B");
    let mut s = f.snapshot();
    for r in &mut s.records {
        if r.id == format!("{}/{}", f.personal, a.task.id) {
            r.value["parent_task_id"] = json!(b.task.id);
        }
        if r.id == format!("{}/{}", f.personal, b.task.id) {
            r.value["parent_task_id"] = json!(a.task.id);
        }
    }
    assert!(validate_snapshot(&s).is_err());
    let mut s = f.snapshot();
    s.records.retain(|r| r.kind != "project");
    assert!(validate_snapshot(&s).is_err());
}
