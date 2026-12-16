use super::*;

fn connect(store: &Store, path: &Path) -> Value {
    store
        .request(
            "projects.connect",
            json!({"path":path,"name":"Ignored custom name","request_id":Uuid::new_v4()}),
        )
        .unwrap()
}
fn view(store: &Store, id: &Value) -> Value {
    store
        .request("projects.get", json!({"project_id":id}))
        .unwrap()
}

#[test]
fn project_folder_rename_updates_path_name_and_preserves_tasks_and_identity() {
    let data = tempfile::tempdir().unwrap();
    let folders = tempfile::tempdir().unwrap();
    let before = folders.path().join("Before");
    fs::create_dir(&before).unwrap();
    let store = Store::new(data.path()).unwrap();
    let connected = connect(&store, &before);
    assert_eq!(connected["name"], "Before");
    assert_eq!(connected["project"]["name"], "Before");
    let task = store.request("tasks.create", json!({"project_id":connected["project_id"],"title":"Keep me","request_id":Uuid::new_v4()})).unwrap();
    let after = folders.path().join("After");
    fs::rename(&before, &after).unwrap();
    let renamed = view(&store, &connected["project_id"]);
    assert_eq!(renamed["canonical_path"], json!(after));
    assert_eq!(renamed["name"], "After");
    assert_eq!(renamed["project"]["name"], "After");
    assert_eq!(renamed["project"]["revision"], 2);
    assert_eq!(renamed["project_id"], connected["project_id"]);
    assert!(renamed["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(
        store
            .request(
                "tasks.get",
                json!({"project_id":connected["project_id"],"task_id":task["task"]["id"]})
            )
            .unwrap()["task"],
        task["task"]
    );
    assert_eq!(
        view(&store, &connected["project_id"])["project"]["revision"],
        2
    );
}

#[test]
fn renamed_parent_rebases_children_and_move_into_registered_project_is_found() {
    let data = tempfile::tempdir().unwrap();
    let folders = tempfile::tempdir().unwrap();
    let parent = folders.path().join("Parent");
    let child = parent.join("Child");
    fs::create_dir_all(&child).unwrap();
    let store = Store::new(data.path()).unwrap();
    let p = connect(&store, &parent);
    let c = connect(&store, &child);
    let renamed = folders.path().join("Renamed");
    fs::rename(&parent, &renamed).unwrap();
    let v = view(&store, &c["project_id"]);
    assert_eq!(v["canonical_path"], json!(renamed.join("Child")));
    assert_eq!(v["parent_project_id"], p["project_id"]);
    let target = folders.path().join("Target");
    fs::create_dir(&target).unwrap();
    let t = connect(&store, &target);
    fs::rename(renamed.join("Child"), target.join("Moved child")).unwrap();
    let moved = view(&store, &c["project_id"]);
    assert_eq!(moved["canonical_path"], json!(target.join("Moved child")));
    assert_eq!(moved["name"], "Moved child");
    assert_eq!(moved["parent_project_id"], t["project_id"]);
}

#[test]
fn ambiguous_marker_copy_or_unsearched_move_does_not_rebind() {
    let data = tempfile::tempdir().unwrap();
    let folders = tempfile::tempdir().unwrap();
    let original = folders.path().join("Original");
    fs::create_dir(&original).unwrap();
    let store = Store::new(data.path()).unwrap();
    let p = connect(&store, &original);
    let first = folders.path().join("First");
    fs::rename(&original, &first).unwrap();
    let second = folders.path().join("Copy");
    fs::create_dir(&second).unwrap();
    fs::copy(
        first.join(".pts-project.json"),
        second.join(".pts-project.json"),
    )
    .unwrap();
    let ambiguous = view(&store, &p["project_id"]);
    assert_eq!(ambiguous["canonical_path"], json!(original));
    assert!(!ambiguous["diagnostics"].as_array().unwrap().is_empty());
    fs::remove_dir_all(&second).unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::rename(&first, outside.path().join("Elsewhere")).unwrap();
    assert_eq!(
        view(&store, &p["project_id"])["canonical_path"],
        json!(original)
    );
    // Manual reconnect safely resolves moves outside the bounded automatic search.
    assert_eq!(
        connect(&store, &outside.path().join("Elsewhere"))["project_id"],
        p["project_id"]
    );
}

#[test]
fn replacing_project_folder_with_symlink_does_not_follow_it() {
    let data = tempfile::tempdir().unwrap();
    let folders = tempfile::tempdir().unwrap();
    let original = folders.path().join("Original");
    fs::create_dir(&original).unwrap();
    let store = Store::new(data.path()).unwrap();
    let p = connect(&store, &original);
    let moved = folders.path().join("Moved");
    fs::rename(&original, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &original).unwrap();
    let result = view(&store, &p["project_id"]);
    assert_eq!(result["canonical_path"], json!(original));
    assert!(!result["diagnostics"].as_array().unwrap().is_empty());
}
