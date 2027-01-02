use super::*;

fn setup() -> (tempfile::TempDir, Store, Value) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path()).unwrap();
    let id = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    (root, store, id)
}
fn create(store: &Store, project: &Value, parent: Value) -> Value {
    store.request("tasks.create", json!({"request_id":Uuid::new_v4(),"project_id":project,"title":"Hierarchy task","parent_task_id":parent})).unwrap()
}
fn update(store: &Store, view: &Value, patch: Value) -> Result<Value> {
    store.request("tasks.update", json!({"request_id":Uuid::new_v4(),"project_id":view["task"]["project_id"],"task_id":view["task"]["id"],"expected_etag":view["etag"],"patch":patch}))
}
fn get(store: &Store, view: &Value) -> Value {
    store
        .request(
            "tasks.get",
            json!({"project_id":view["task"]["project_id"],"task_id":view["task"]["id"]}),
        )
        .unwrap()
}
fn mutate(store: &Store, view: &Value, method: &str) -> Value {
    store.request(method, json!({"request_id":Uuid::new_v4(),"project_id":view["task"]["project_id"],"task_id":view["task"]["id"],"expected_etag":view["etag"]})).unwrap()
}
fn path(store: &Store, view: &Value) -> PathBuf {
    let project = Uuid::parse_str(view["task"]["project_id"].as_str().unwrap()).unwrap();
    PathBuf::from(store.entry(project).unwrap().canonical_path)
        .join(".tasks/tasks")
        .join(format!("{}.json", view["task"]["id"].as_str().unwrap()))
}
fn legacy(store: &Store, view: &Value) -> (PathBuf, Vec<u8>) {
    let path = path(store, view);
    let mut task = view["task"].clone();
    task["schema_version"] = json!(1);
    task.as_object_mut().unwrap().remove("parent_task_id");
    let raw = bytes(&task).unwrap();
    fs::write(&path, &raw).unwrap();
    (path, raw)
}

#[test]
fn legacy_read_preserves_bytes_and_etag_then_migrates_with_exact_backup() {
    let (root, store, project) = setup();
    let original = create(&store, &project, Value::Null);
    let (file, raw) = legacy(&store, &original);
    let read = get(&store, &original);
    assert_eq!(read["task"]["schema_version"], 2);
    assert_eq!(read["task"]["parent_task_id"], Value::Null);
    assert_eq!(read["etag"], hash(&raw));
    assert_eq!(fs::read(&file).unwrap(), raw);
    let params = json!({"request_id":Uuid::new_v4(),"project_id":project,"task_id":read["task"]["id"],"expected_etag":read["etag"],"patch":{"description":"Preserved description","due":{"kind":"date","date":"2027-01-02"}}});
    let changed = store.request("tasks.update", params.clone()).unwrap();
    assert_eq!(changed["task"]["schema_version"], 2);
    assert_eq!(changed["task"]["revision"], 2);
    let backup = file
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(".runtime/migration-backups")
        .join(file.file_stem().unwrap())
        .join(format!("{}.json", hash(&raw)));
    assert_eq!(fs::read(backup).unwrap(), raw);
    drop(store);
    let reopened = Store::new(root.path()).unwrap();
    assert_eq!(reopened.request("tasks.update", params).unwrap(), changed);
    let persisted = get(&reopened, &changed);
    assert_eq!(persisted["task"], changed["task"]);
    assert_eq!(persisted["etag"], changed["etag"]);
}

#[test]
fn failed_backup_preserves_legacy_task_and_rejects_symlink() {
    use std::os::unix::fs::symlink;
    let (_root, store, project) = setup();
    let original = create(&store, &project, Value::Null);
    let (file, raw) = legacy(&store, &original);
    let read = get(&store, &original);
    let foreign = tempfile::tempdir().unwrap();
    let backup_root = file
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(".runtime/migration-backups");
    symlink(foreign.path(), &backup_root).unwrap();
    assert!(update(&store, &read, json!({"description":"must not persist"})).is_err());
    assert_eq!(fs::read(&file).unwrap(), raw);
    assert_eq!(fs::read_dir(foreign.path()).unwrap().count(), 0);
}

#[test]
fn parent_validation_reparent_detach_and_non_cascading_lifecycle() {
    let (root, store, project) = setup();
    let parent = create(&store, &project, Value::Null);
    let child = create(&store, &project, parent["task"]["id"].clone());
    let grandchild = create(&store, &project, child["task"]["id"].clone());
    let cycle = update(
        &store,
        &parent,
        json!({"parent_task_id":grandchild["task"]["id"]}),
    )
    .unwrap_err();
    assert_eq!(json!(cycle.code), "VALIDATION_ERROR");
    assert!(cycle.field_errors.contains_key("parent_task_id"));
    assert!(
        update(
            &store,
            &child,
            json!({"parent_task_id":child["task"]["id"]})
        )
        .is_err()
    );
    let external = tempfile::tempdir().unwrap();
    let other = store
        .request(
            "projects.connect",
            json!({"request_id":Uuid::new_v4(),"path":external.path()}),
        )
        .unwrap();
    let cross = store.request("tasks.create", json!({"request_id":Uuid::new_v4(),"project_id":other["project_id"],"title":"Cross project","parent_task_id":parent["task"]["id"]})).unwrap_err();
    assert_eq!(json!(cross.code), "VALIDATION_ERROR");
    let done = update(
        &store,
        &parent,
        json!({"status":"done","outcome":"Проверено"}),
    )
    .unwrap();
    assert_eq!(get(&store, &child)["task"]["status"], "todo");
    let deleted = mutate(&store, &done, "tasks.delete");
    assert!(store.request("tasks.create", json!({"request_id":Uuid::new_v4(),"project_id":project,"title":"Deleted parent","parent_task_id":parent["task"]["id"]})).is_err());
    let child = update(&store, &child, json!({"description":"Still editable"})).unwrap();
    assert_eq!(child["task"]["parent_task_id"], parent["task"]["id"]);
    assert_eq!(get(&store, &grandchild)["task"]["deleted_at"], Value::Null);
    let restored = mutate(&store, &deleted, "tasks.restore");
    assert_eq!(
        get(&store, &child)["task"]["parent_task_id"],
        restored["task"]["id"]
    );
    let detached = update(&store, &child, json!({"parent_task_id":null})).unwrap();
    assert_eq!(detached["task"]["parent_task_id"], Value::Null);
    let copied = store.request("tasks.copy", json!({"request_id":Uuid::new_v4(),"project_id":project,"task_id":grandchild["task"]["id"],"expected_etag":grandchild["etag"],"target_project_id":project})).unwrap();
    assert_eq!(copied["task"]["parent_task_id"], Value::Null);
    assert_eq!(
        get(&store, &grandchild)["task"]["parent_task_id"],
        child["task"]["id"]
    );
    drop(store);
    let reopened = Store::new(root.path()).unwrap();
    assert_eq!(
        get(&reopened, &grandchild)["task"]["parent_task_id"],
        child["task"]["id"]
    );
}

#[test]
fn task_versions_and_required_parent_are_strict() {
    let (_root, store, project) = setup();
    let view = create(&store, &project, Value::Null);
    let mut task = view["task"].clone();
    task.as_object_mut().unwrap().remove("parent_task_id");
    assert!(decode_task(task.clone()).is_err());
    task["schema_version"] = json!(1);
    assert!(decode_task(task.clone()).is_ok());
    task["parent_task_id"] = Value::Null;
    assert!(decode_task(task.clone()).is_err());
    task["schema_version"] = json!(3);
    assert_eq!(
        json!(decode_task(task).unwrap_err().code),
        "UNSUPPORTED_SCHEMA"
    );
    let mut project = store
        .request("projects.get", json!({"project_id":project}))
        .unwrap()["project"]
        .clone();
    project["schema_version"] = json!(2);
    let project: Project = decode(project).unwrap();
    assert_eq!(
        json!(project.validate().unwrap_err().code),
        "UNSUPPORTED_SCHEMA"
    );
}

#[test]
fn legacy_complete_and_pending_receipts_remain_replayable() {
    let (root, store, project) = setup();
    for complete in [true, false] {
        let params =
            json!({"request_id":Uuid::new_v4(),"project_id":project,"title":"Legacy receipt"});
        let created = store.request("tasks.create", params.clone()).unwrap();
        let (file, raw) = legacy(&store, &created);
        let receipt_file = fs::read_dir(root.path().join("journal"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                let receipt: Value = serde_json::from_slice(&fs::read(p).unwrap()).unwrap();
                receipt["result"]["task"]["id"] == created["task"]["id"]
            })
            .unwrap();
        let mut receipt: Value = serde_json::from_slice(&fs::read(&receipt_file).unwrap()).unwrap();
        let legacy_task: Value = serde_json::from_slice(&raw).unwrap();
        receipt["result"]["task"] = legacy_task;
        receipt["result"]["etag"] = json!(hash(&raw));
        receipt["after"] = json!(String::from_utf8(raw.clone()).unwrap());
        receipt["complete"] = json!(complete);
        fs::write(&receipt_file, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
        if !complete {
            fs::remove_file(&file).unwrap();
        }
        let replay = store.request("tasks.create", params).unwrap();
        assert_eq!(replay["task"]["schema_version"], 2);
        assert_eq!(replay["task"]["parent_task_id"], Value::Null);
        assert_eq!(fs::read(file).unwrap(), raw);
    }
}

#[test]
fn pending_reparent_rechecks_ancestors_before_retry_commit() {
    use std::os::unix::fs::symlink;
    let (_root, store, project) = setup();
    let a = create(&store, &project, Value::Null);
    let b = create(&store, &project, Value::Null);
    let (a_file, a_raw) = legacy(&store, &a);
    let a = get(&store, &a);
    let foreign = tempfile::tempdir().unwrap();
    let backup_root = a_file
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(".runtime/migration-backups");
    symlink(foreign.path(), &backup_root).unwrap();
    let params = json!({"request_id":Uuid::new_v4(),"project_id":project,"task_id":a["task"]["id"],"expected_etag":a["etag"],"patch":{"parent_task_id":b["task"]["id"]}});
    assert!(store.request("tasks.update", params.clone()).is_err());
    let b = update(&store, &b, json!({"parent_task_id":a["task"]["id"]})).unwrap();
    fs::remove_file(backup_root).unwrap();
    let error = store.request("tasks.update", params).unwrap_err();
    assert_eq!(json!(error.code), "VALIDATION_ERROR");
    assert_eq!(fs::read(a_file).unwrap(), a_raw);
    assert_eq!(get(&store, &b)["task"]["parent_task_id"], a["task"]["id"]);
    // A changed draft with a fresh request can still migrate and save successfully.
    let recovered = update(&store, &a, json!({"description":"New draft"})).unwrap();
    assert_eq!(recovered["task"]["parent_task_id"], Value::Null);
}
