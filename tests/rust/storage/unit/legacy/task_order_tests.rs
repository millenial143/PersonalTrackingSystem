use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn setup() -> (tempfile::TempDir, Store, Value, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path()).unwrap();
    let project = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    let dir = store
        .checked_project(decode(project.clone()).unwrap())
        .unwrap()
        .2;
    (temp, store, project, dir)
}
fn create(store: &Store, project: &Value, title: &str) -> Value {
    store
        .request(
            "tasks.create",
            json!({"project_id":project,"request_id":Uuid::new_v4(),"title":title}),
        )
        .unwrap()
}
fn update(store: &Store, view: &Value, patch: Value) -> Value {
    store.request("tasks.update", json!({"project_id":view["task"]["project_id"],"task_id":view["task"]["id"],"expected_etag":view["etag"],"request_id":Uuid::new_v4(),"patch":patch})).unwrap()
}
fn listing(store: &Store, project: &Value) -> Value {
    store
        .request(
            "tasks.list",
            json!({"project_id":project,"include_done":true}),
        )
        .unwrap()
}
fn move_request(project: &Value, from: &Value, to: &Value, placement: &str, list: &Value) -> Value {
    json!({"project_id":project,"request_id":Uuid::new_v4(),"task_id":from["task"]["id"],"target_task_id":to["task"]["id"],"placement":placement,"expected_order_etag":list["order_etag"]})
}
fn titles(list: &Value) -> Vec<String> {
    list["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|view| view["task"]["title"].as_str().unwrap().to_owned())
        .collect()
}
fn task_bytes(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = fs::read_dir(dir.join("tasks"))
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let data = fs::read(&path).unwrap();
            (path, data)
        })
        .collect::<Vec<_>>();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}
fn receipt_path(store: &Store, request: &Value) -> PathBuf {
    store.root.join("journal").join(format!(
        "{}.json",
        hash(
            format!(
                "{}:tasks.reorder:{}",
                store.caller,
                request["request_id"].as_str().unwrap()
            )
            .as_bytes()
        )
    ))
}

#[test]
fn manual_order_survives_restart_without_rewriting_tasks_and_append_is_deterministic() {
    let (temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let a = update(&store, &a, json!({"status":"doing"}));
    let original = task_bytes(&dir);
    let before = listing(&store, &project);
    assert!(before["order_etag"].is_string());
    assert_eq!(titles(&before), ["A", "B"]);
    assert!(!dir.join("task-order.json").exists());
    let request = move_request(&project, &b, &a, "before", &before);
    let saved = store.request("tasks.reorder", request.clone()).unwrap();
    assert_eq!(titles(&listing(&store, &project)), ["B", "A"]);
    assert_eq!(listing(&store, &project)["order_etag"], saved["order_etag"]);
    assert_eq!(task_bytes(&dir), original);
    assert_eq!(
        store.request("tasks.reorder", request.clone()).unwrap(),
        saved
    );
    let store = Store::new(temp.path()).unwrap();
    assert_eq!(titles(&listing(&store, &project)), ["B", "A"]);
    let c = create(&store, &project, "C");
    update(
        &store,
        &c,
        json!({"status":"doing","priority":"high","due":{"kind":"date","date":"2027-01-01"}}),
    );
    assert_eq!(titles(&listing(&store, &project)), ["B", "A", "C"]);
    // Implicit/multi-project lists retain the old automatic sorting contract.
    let global = store
        .request("tasks.list", json!({"include_done":true}))
        .unwrap();
    assert!(global["order_etag"].is_null());
    assert_eq!(titles(&global), ["C", "A", "B"]);
    store
        .request(
            "tasks.reorder",
            move_request(&project, &a, &b, "before", &listing(&store, &project)),
        )
        .unwrap();
    assert_eq!(titles(&listing(&store, &project)), ["A", "B", "C"]);
    // Replaying the first request must not roll back a later move.
    assert_eq!(store.request("tasks.reorder", request).unwrap(), saved);
    assert_eq!(titles(&listing(&store, &project)), ["A", "B", "C"]);
}

#[test]
fn relative_move_uses_full_snapshot_and_invalidates_pagination_without_changing_task_etags() {
    let (_temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let c = create(&store, &project, "C");
    // Establish a known order independent of equal creation millisecond timestamps.
    store
        .request(
            "tasks.reorder",
            move_request(&project, &b, &a, "after", &listing(&store, &project)),
        )
        .unwrap();
    store
        .request(
            "tasks.reorder",
            move_request(&project, &c, &b, "after", &listing(&store, &project)),
        )
        .unwrap();
    let first = store
        .request(
            "tasks.list",
            json!({"project_id":project,"include_done":true,"limit":2}),
        )
        .unwrap();
    assert_eq!(titles(&first), ["A", "B"]);
    let second = store.request("tasks.list", json!({"project_id":project,"include_done":true,"limit":2,"cursor":first["next_cursor"]})).unwrap();
    assert_eq!(titles(&second), ["C"]);
    assert_eq!(first["order_etag"], second["order_etag"]);
    let filtered = store
        .request("tasks.list", json!({"project_id":project,"query":"A"}))
        .unwrap();
    assert_eq!(titles(&filtered), ["A"]);
    assert_eq!(filtered["order_etag"], first["order_etag"]);
    let raw = task_bytes(&dir);
    store
        .request(
            "tasks.reorder",
            move_request(&project, &a, &b, "after", &first),
        )
        .unwrap();
    assert_eq!(titles(&listing(&store, &project)), ["B", "A", "C"]);
    assert_eq!(task_bytes(&dir), raw);
    let error = store.request("tasks.list",json!({"project_id":project,"include_done":true,"limit":2,"cursor":first["next_cursor"]})).unwrap_err();
    assert!(matches!(error.code, ErrorCode::CursorExpired));
}

#[test]
fn stale_reorder_detects_unloaded_membership_status_and_order_changes() {
    let (_temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let old = listing(&store, &project);
    create(&store, &project, "Unloaded");
    let request = move_request(&project, &a, &b, "after", &old);
    assert!(matches!(
        store.request("tasks.reorder", request).unwrap_err().code,
        ErrorCode::Conflict
    ));
    assert!(!dir.join("task-order.json").exists());
    let old = listing(&store, &project);
    let b = update(&store, &b, json!({"status":"waiting"}));
    assert!(matches!(
        store
            .request(
                "tasks.reorder",
                move_request(&project, &a, &b, "after", &old)
            )
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    let before = listing(&store, &project);
    store
        .request(
            "tasks.reorder",
            move_request(&project, &a, &b, "after", &before),
        )
        .unwrap();
    let bytes = fs::read(dir.join("task-order.json")).unwrap();
    assert!(matches!(
        store
            .request(
                "tasks.reorder",
                move_request(&project, &b, &a, "after", &before)
            )
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    assert_eq!(fs::read(dir.join("task-order.json")).unwrap(), bytes);
}

#[test]
fn sections_deleted_tasks_copy_and_restore_preserve_order_without_reparenting() {
    let (_temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let b = update(&store, &b, json!({"parent_task_id":a["task"]["id"]}));
    store
        .request(
            "tasks.reorder",
            move_request(&project, &b, &a, "before", &listing(&store, &project)),
        )
        .unwrap();
    let done = update(&store, &a, json!({"status":"done","outcome":"Проверено"}));
    let raw = fs::read(dir.join("task-order.json")).unwrap();
    assert!(matches!(
        store
            .request(
                "tasks.reorder",
                move_request(&project, &b, &done, "before", &listing(&store, &project))
            )
            .unwrap_err()
            .code,
        ErrorCode::ValidationError
    ));
    assert_eq!(fs::read(dir.join("task-order.json")).unwrap(), raw);
    let deleted=store.request("tasks.delete",json!({"project_id":project,"task_id":b["task"]["id"],"expected_etag":b["etag"],"request_id":Uuid::new_v4()})).unwrap();
    assert!(matches!(
        store
            .request(
                "tasks.reorder",
                move_request(
                    &project,
                    &deleted,
                    &done,
                    "before",
                    &listing(&store, &project)
                )
            )
            .unwrap_err()
            .code,
        ErrorCode::ValidationError
    ));
    let restored=store.request("tasks.restore",json!({"project_id":project,"task_id":deleted["task"]["id"],"expected_etag":deleted["etag"],"request_id":Uuid::new_v4()})).unwrap();
    assert_eq!(restored["task"]["parent_task_id"], a["task"]["id"]);
    assert_eq!(titles(&listing(&store, &project)), ["B", "A"]);
    let copied=store.request("tasks.copy",json!({"project_id":project,"target_project_id":project,"task_id":restored["task"]["id"],"expected_etag":restored["etag"],"request_id":Uuid::new_v4()})).unwrap();
    let list = listing(&store, &project);
    assert_eq!(list["tasks"][0]["task"]["id"], restored["task"]["id"]);
    assert_eq!(list["tasks"][1]["task"]["id"], copied["task"]["id"]);
    assert_eq!(list["tasks"][2]["task"]["id"], done["task"]["id"]);
}

#[test]
fn bad_order_files_leave_tasks_visible_and_are_never_overwritten() {
    for kind in [
        "malformed",
        "unsupported",
        "wrong_project",
        "duplicate",
        "oversized",
        "symlink",
        "hardlink",
    ] {
        let (temp, store, project, dir) = setup();
        let a = create(&store, &project, "A");
        let b = create(&store, &project, "B");
        let healthy = listing(&store, &project);
        let path = dir.join("task-order.json");
        let valid = json!({"schema_version":1,"project_id":project,"task_ids":[a["task"]["id"],b["task"]["id"]]});
        let mut data = serde_json::to_vec(&valid).unwrap();
        match kind {
            "malformed" => data = b"bad json".to_vec(),
            "unsupported" => {
                let mut v = valid.clone();
                v["schema_version"] = json!(2);
                data = serde_json::to_vec(&v).unwrap();
            }
            "wrong_project" => {
                let mut v = valid.clone();
                v["project_id"] = json!(Uuid::new_v4());
                data = serde_json::to_vec(&v).unwrap();
            }
            "duplicate" => {
                let mut v = valid.clone();
                v["task_ids"] = json!([a["task"]["id"], a["task"]["id"]]);
                data = serde_json::to_vec(&v).unwrap();
            }
            "oversized" => data = vec![b' '; 1024 * 1024 + 1],
            _ => {}
        }
        if matches!(kind, "symlink" | "hardlink") {
            let foreign = temp.path().join("foreign-order.json");
            fs::write(&foreign, &data).unwrap();
            if kind == "symlink" {
                symlink(&foreign, &path).unwrap();
            } else {
                fs::hard_link(&foreign, &path).unwrap();
            }
        } else {
            fs::write(&path, &data).unwrap();
        }
        let list = listing(&store, &project);
        assert_eq!(list["tasks"].as_array().unwrap().len(), 2, "{kind}");
        assert!(list["order_etag"].is_null(), "{kind}");
        assert!(
            !list["diagnostics"].as_array().unwrap().is_empty(),
            "{kind}"
        );
        assert!(
            store
                .request(
                    "tasks.reorder",
                    move_request(&project, &a, &b, "after", &healthy)
                )
                .is_err(),
            "{kind}"
        );
        assert_eq!(fs::read(&path).unwrap(), data, "{kind}");
    }
}

#[test]
fn read_only_and_foreign_target_refuse_reorder() {
    let (_temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let list = listing(&store, &project);
    let mut request = move_request(&project, &a, &b, "after", &list);
    request["target_task_id"] = json!(Uuid::new_v4());
    assert!(matches!(
        store.request("tasks.reorder", request).unwrap_err().code,
        ErrorCode::NotFound
    ));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    let result = store.request(
        "tasks.reorder",
        move_request(&project, &a, &b, "after", &list),
    );
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(result.unwrap_err().code, ErrorCode::ReadOnly));
    assert!(!dir.join("task-order.json").exists());
}

#[test]
fn pending_reorder_rechecks_project_before_commit_and_committed_replay_never_rolls_back() {
    let (_temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let request = move_request(&project, &a, &b, "after", &listing(&store, &project));
    let result = store.request("tasks.reorder", request.clone()).unwrap();
    let receipt_file = receipt_path(&store, &request);
    let (mut receipt, etag): (Receipt, String) = load(&receipt_file).unwrap();
    receipt.complete = false;
    save_receipt(&receipt_file, &receipt, Some(&etag)).unwrap();
    // Commit exists, only completion marker was lost: replay succeeds.
    assert_eq!(
        store.request("tasks.reorder", request.clone()).unwrap(),
        result
    );
    let (_, etag): (Receipt, String) = load(&receipt_file).unwrap();
    save_receipt(&receipt_file, &receipt, Some(&etag)).unwrap();
    fs::remove_file(dir.join("task-order.json")).unwrap();
    // Prepared intent with original snapshot can be committed after restart/retry.
    assert_eq!(
        store.request("tasks.reorder", request.clone()).unwrap(),
        result
    );
    let (_, etag): (Receipt, String) = load(&receipt_file).unwrap();
    save_receipt(&receipt_file, &receipt, Some(&etag)).unwrap();
    fs::remove_file(dir.join("task-order.json")).unwrap();
    update(&store, &b, json!({"status":"done","outcome":"Проверено"}));
    assert!(matches!(
        store
            .request("tasks.reorder", request.clone())
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    assert!(!dir.join("task-order.json").exists());
    // Restore the committed outcome and receipt; subsequent task changes do not
    // invalidate an already committed idempotent response or rewrite its file.
    fs::write(dir.join("task-order.json"), receipt.after.as_bytes()).unwrap();
    receipt.complete = true;
    let (_, etag): (Receipt, String) = load(&receipt_file).unwrap();
    save_receipt(&receipt_file, &receipt, Some(&etag)).unwrap();
    assert_eq!(
        store.request("tasks.reorder", request.clone()).unwrap(),
        result
    );
    let mut mismatch = request;
    mismatch["placement"] = json!("before");
    assert!(matches!(
        store.request("tasks.reorder", mismatch).unwrap_err().code,
        ErrorCode::IdempotencyMismatch
    ));
}

#[test]
fn order_limit_and_corrupt_task_diagnostics_cannot_destroy_unseen_ids() {
    let (_temp, store, project, dir) = setup();
    let a = create(&store, &project, "A");
    let b = create(&store, &project, "B");
    let unknown = Uuid::new_v4();
    let data=serde_json::to_vec(&json!({"schema_version":1,"project_id":project,"task_ids":[unknown,b["task"]["id"],a["task"]["id"]]})).unwrap();
    fs::write(dir.join("task-order.json"), data).unwrap();
    store
        .request(
            "tasks.reorder",
            move_request(&project, &a, &b, "before", &listing(&store, &project)),
        )
        .unwrap();
    let order: Value =
        serde_json::from_slice(&fs::read(dir.join("task-order.json")).unwrap()).unwrap();
    assert_eq!(order["task_ids"][0], json!(unknown));
    let good = listing(&store, &project);
    fs::write(
        dir.join("tasks").join(format!("{}.json", Uuid::new_v4())),
        b"broken",
    )
    .unwrap();
    let partial = listing(&store, &project);
    assert_eq!(partial["tasks"].as_array().unwrap().len(), 2);
    assert!(partial["order_etag"].is_null());
    assert!(matches!(
        store
            .request(
                "tasks.reorder",
                move_request(&project, &a, &b, "after", &good)
            )
            .unwrap_err()
            .code,
        ErrorCode::RecoveryRequired
    ));
    let too_many = json!({"schema_version":1,"project_id":project,"task_ids":(0..20001).map(|_|Uuid::new_v4()).collect::<Vec<_>>()});
    assert!(
        task_order::validate_order(
            &serde_json::to_vec(&too_many).unwrap(),
            decode(project).unwrap()
        )
        .is_err()
    );
}
