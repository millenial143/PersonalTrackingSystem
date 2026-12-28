use super::*;
use std::os::unix::fs::symlink;

fn fixture() -> (tempfile::TempDir, Store, Value) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path()).unwrap();
    let personal =
        store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    (root, store, personal)
}
fn create(store: &Store, project: &Value, title: &str) -> Value {
    store
        .request(
            "tasks.create",
            json!({"project_id":project,"title":title,"request_id":Uuid::new_v4()}),
        )
        .unwrap()
}
fn update(store: &Store, task: &Value, patch: Value) -> Result<Value> {
    store.request("tasks.update",json!({"project_id":task["task"]["project_id"],"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":Uuid::new_v4(),"patch":patch}))
}
fn connect(store: &Store, folder: &Path) -> Value {
    store
        .request(
            "projects.connect",
            json!({"path":folder,"request_id":Uuid::new_v4()}),
        )
        .unwrap()["project_id"]
        .clone()
}
fn list(store: &Store, id: &Value) -> Value {
    store
        .request("tasks.list", json!({"project_id":id,"include_done":true}))
        .unwrap()
}

#[test]
fn sqlite_is_authoritative_and_folder_contains_only_marker() {
    let (_root, store, _) = fixture();
    let folder = tempfile::tempdir().unwrap();
    let id = connect(&store, folder.path());
    let task = create(&store, &id, "SQLite task");
    assert!(folder.path().join(".pts-project.json").exists());
    assert!(!folder.path().join(".tasks").exists());
    let moved = folder.path().with_extension("moved-test");
    fs::rename(folder.path(), &moved).unwrap();
    let view = store
        .request("projects.get", json!({"project_id":id}))
        .unwrap();
    assert_eq!(view["availability"], "available");
    assert!(view["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(view["canonical_path"], json!(moved));
    let changed = update(&store, &task, json!({"description":"Folder offline"})).unwrap();
    assert_eq!(changed["task"]["description"], "Folder offline");
    assert_eq!(connect(&store, &moved), id);
    assert_eq!(
        list(&store, &id)["tasks"][0]["task"]["id"],
        task["task"]["id"]
    );
    fs::rename(moved, folder.path()).unwrap();
}
#[test]
fn create_export_open_and_missing_database_recovery_are_independent() {
    let (root, store, personal) = fixture();
    create(&store, &personal, "Original");
    let initial = store.request("database.get", json!({})).unwrap();
    let copy = root.path().join("copy.sqlite3");
    let export = store
        .request(
            "database.export",
            json!({"path":copy,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    assert_eq!(export["database_id"], initial["database_id"]);
    assert_ne!(export["context"], initial["context"]);
    assert_eq!(
        store.request("database.get", json!({})).unwrap()["path"],
        initial["path"]
    );
    let fresh = root.path().join("fresh.sqlite3");
    let created = store
        .request(
            "database.create",
            json!({"path":fresh,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    assert_ne!(created["database_id"], initial["database_id"]);
    let p = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    assert_eq!(list(&store, &p)["tasks"], json!([]));
    fs::rename(&fresh, root.path().join("moved.sqlite3")).unwrap();
    let missing = store.request("database.get", json!({})).unwrap();
    assert_eq!(missing["available"], false);
    assert_eq!(missing["context"], created["context"]);
    assert!(store.request("projects.list", json!({})).is_err());
    assert!(!fresh.exists());
    store
        .request(
            "database.open",
            json!({"path":copy,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    assert_eq!(
        list(&store, &personal)["tasks"][0]["task"]["title"],
        "Original"
    );
    let unrelated = root.path().join("not-a-database");
    fs::write(&unrelated, b"unrelated").unwrap();
    assert!(
        store
            .request(
                "database.open",
                json!({"path":unrelated,"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
    assert_eq!(
        store.request("database.get", json!({})).unwrap()["path"],
        export["path"]
    );
    assert!(
        store
            .request(
                "database.create",
                json!({"path":copy,"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
}
#[test]
fn mutation_transactions_cas_idempotency_hierarchy_and_order_survive_reopen() {
    let (root, store, id) = fixture();
    let params = json!({"project_id":id,"title":"parent","request_id":Uuid::new_v4()});
    let parent = store.request("tasks.create", params.clone()).unwrap();
    assert_eq!(
        store.request("tasks.create", params.clone()).unwrap(),
        parent
    );
    let mut mismatch = params;
    mismatch["title"] = json!("other");
    assert!(matches!(
        store.request("tasks.create", mismatch).unwrap_err().code,
        ErrorCode::IdempotencyMismatch
    ));
    let child=store.request("tasks.create",json!({"project_id":id,"title":"child","parent_task_id":parent["task"]["id"],"request_id":Uuid::new_v4()})).unwrap();
    assert!(
        update(
            &store,
            &parent,
            json!({"parent_task_id":child["task"]["id"]})
        )
        .is_err()
    );
    let changed=update(&store,&parent,json!({"description":"saved","planned_on":"2026-12-09","due":{"kind":"date","date":"2026-12-08"}})).unwrap();
    assert!(matches!(
        update(&store, &parent, json!({"title":"stale"}))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    let rows = list(&store, &id);
    let reorder = json!({"project_id":id,"task_id":child["task"]["id"],"target_task_id":parent["task"]["id"],"placement":"before","expected_order_etag":rows["order_etag"],"request_id":Uuid::new_v4()});
    let moved = store.request("tasks.reorder", reorder.clone()).unwrap();
    assert_eq!(store.request("tasks.reorder", reorder).unwrap(), moved);
    let reopened = Store::new(root.path()).unwrap();
    let rows = list(&reopened, &id);
    assert_eq!(rows["tasks"][0]["task"]["id"], child["task"]["id"]);
    assert_eq!(rows["tasks"][1]["etag"], changed["etag"]);
    let cleared = update(&reopened, &changed, json!({"planned_on":null})).unwrap();
    assert_eq!(cleared["task"]["due"], changed["task"]["due"]);
    let deleted=reopened.request("tasks.delete",json!({"project_id":id,"task_id":changed["task"]["id"],"expected_etag":cleared["etag"],"request_id":Uuid::new_v4()})).unwrap();
    assert_eq!(list(&reopened, &id)["tasks"].as_array().unwrap().len(), 1);
    let restored=reopened.request("tasks.restore",json!({"project_id":id,"task_id":changed["task"]["id"],"expected_etag":deleted["etag"],"request_id":Uuid::new_v4()})).unwrap();
    assert!(restored["task"]["deleted_at"].is_null());
    assert_eq!(list(&reopened, &id)["tasks"].as_array().unwrap().len(), 2);
}
#[test]
fn migrate_legacy_exact_files_ids_deleted_order_and_receipts_once() {
    let root = tempfile::tempdir().unwrap();
    let old = legacy::Store::new(root.path()).unwrap().for_caller("owner");
    let id = old.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    let request = json!({"project_id":id,"title":"From old","request_id":Uuid::new_v4()});
    let original = old.request("tasks.create", request.clone()).unwrap();
    let other = old
        .request(
            "tasks.create",
            json!({"project_id":id,"title":"deleted","request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let deleted=old.request("tasks.delete",json!({"project_id":id,"task_id":other["task"]["id"],"expected_etag":other["etag"],"request_id":Uuid::new_v4()})).unwrap();
    let path = root
        .path()
        .join("personal/.tasks/tasks")
        .join(format!("{}.json", original["task"]["id"].as_str().unwrap()));
    let before = fs::read(&path).unwrap();
    let store = Store::new(root.path()).unwrap();
    assert_eq!(list(&store, &id)["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(store.request("tasks.create", request).unwrap(), original);
    let trash = store
        .request("dashboard.get", json!({"view":"trash"}))
        .unwrap();
    assert_eq!(
        trash["sections"][0]["tasks"][0]["task"]["id"],
        deleted["task"]["id"]
    );
    let changed = update(&store, &original, json!({"title":"Only DB changes"})).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        list(&Store::new(root.path()).unwrap(), &id)["tasks"][0]["task"],
        changed["task"]
    );
}
#[test]
fn task_dates_preserve_unknown_legacy_values_and_record_new_transitions() {
    let root = tempfile::tempdir().unwrap();
    let old = legacy::Store::new(root.path()).unwrap().for_caller("owner");
    let project = old.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    let request = json!({"project_id":project,"title":"Legacy dates","request_id":Uuid::new_v4()});
    let created = old.request("tasks.create", request).unwrap();
    assert!(created["task"]["created_at"].is_string());
    assert!(created["task"]["completed_at"].is_null());
    let id = created["task"]["id"].as_str().unwrap();
    let done = old
        .request(
            "tasks.update",
            json!({
                "project_id":project,"task_id":id,"expected_etag":created["etag"],
                "request_id":Uuid::new_v4(),"patch":{"status":"done","outcome":"Finished"}
            }),
        )
        .unwrap();
    assert!(done["task"]["completed_at"].is_string());
    let file = root
        .path()
        .join("personal/.tasks/tasks")
        .join(format!("{id}.json"));
    let mut historical = done["task"].clone();
    let fields = historical.as_object_mut().unwrap();
    fields.remove("created_at");
    fields.remove("completed_at");
    fs::write(file, serde_json::to_vec(&historical).unwrap()).unwrap();

    let migrated = Store::new(root.path()).unwrap();
    let read = migrated
        .request("tasks.get", json!({"project_id":project,"task_id":id}))
        .unwrap();
    assert_eq!(read["task"]["status"], "done");
    assert!(read["task"]["created_at"].is_null());
    assert!(read["task"]["completed_at"].is_null());
    let edited = update(
        &migrated,
        &read,
        json!({"description":"Edit without inventing dates"}),
    )
    .unwrap();
    assert!(edited["task"]["created_at"].is_null());
    assert!(edited["task"]["completed_at"].is_null());
    let reopened = update(&migrated, &edited, json!({"status":"todo"})).unwrap();
    let completed = update(
        &migrated,
        &reopened,
        json!({"status":"done","outcome":"Finished again"}),
    )
    .unwrap();
    assert!(completed["task"]["created_at"].is_null());
    assert!(completed["task"]["completed_at"].is_string());
}

#[test]
fn corrupt_legacy_aborts_without_partial_database_or_locator() {
    let root = tempfile::tempdir().unwrap();
    let old = legacy::Store::new(root.path()).unwrap().for_caller("owner");
    let id = old.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    let created = old
        .request(
            "tasks.create",
            json!({"project_id":id,"title":"Broken","request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let path = root
        .path()
        .join("personal/.tasks/tasks")
        .join(format!("{}.json", created["task"]["id"].as_str().unwrap()));
    fs::write(&path, b"broken").unwrap();
    let store = Store::new(root.path()).unwrap();
    assert!(store.request("projects.list", json!({})).is_err());
    assert!(!root.path().join("tasks.sqlite3").exists());
    assert!(!root.path().join("active-database.json").exists());
    assert_eq!(fs::read(path).unwrap(), b"broken");
}
#[test]
fn unavailable_legacy_project_retains_pending_import_and_recovers_on_connect() {
    let root = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let old = legacy::Store::new(root.path()).unwrap().for_caller("owner");
    old.request("projects.list", json!({})).unwrap();
    let project = old
        .request(
            "projects.connect",
            json!({"path":folder.path(),"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let id = project["project_id"].clone();
    let task = old
        .request(
            "tasks.create",
            json!({"project_id":id,"title":"Recover me","request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let moved = root.path().join("moved-project");
    fs::rename(folder.path(), &moved).unwrap();
    let store = Store::new(root.path()).unwrap();
    let pending = store
        .request("projects.get", json!({"project_id":id}))
        .unwrap();
    assert_eq!(pending["availability"], "read_only");
    assert!(!pending["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(connect(&store, &moved), id);
    assert_eq!(list(&store, &id)["tasks"][0]["task"], task["task"]);
    assert_eq!(
        store
            .request("projects.get", json!({"project_id":id}))
            .unwrap()["availability"],
        "available"
    );
    fs::rename(moved, folder.path()).unwrap();
}
#[test]
fn existing_marker_recovers_paths_but_live_duplicate_is_rejected() {
    let (_root, store, _) = fixture();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let id = connect(&store, first.path());
    fs::copy(
        first.path().join(".pts-project.json"),
        second.path().join(".pts-project.json"),
    )
    .unwrap();
    assert!(matches!(
        store
            .request(
                "projects.connect",
                json!({"path":second.path(),"request_id":Uuid::new_v4()})
            )
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    assert_eq!(list(&store, &id)["tasks"], json!([]));
}
#[test]
fn database_and_markers_reject_symlinks_hardlinks_and_unsupported_schema() {
    let (root, store, _) = fixture();
    let link = root.path().join("linked.sqlite3");
    symlink(root.path().join("tasks.sqlite3"), &link).unwrap();
    assert!(
        store
            .request(
                "database.open",
                json!({"path":link,"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
    let copied = root.path().join("bad.sqlite3");
    fs::copy(root.path().join("tasks.sqlite3"), &copied).unwrap();
    let conn = Connection::open(&copied).unwrap();
    conn.execute_batch("PRAGMA user_version=999;").unwrap();
    drop(conn);
    assert!(matches!(
        store
            .request(
                "database.open",
                json!({"path":copied,"request_id":Uuid::new_v4()})
            )
            .unwrap_err()
            .code,
        ErrorCode::UnsupportedSchema
    ));
    let hard = root.path().join("hard.sqlite3");
    fs::hard_link(&copied, &hard).unwrap();
    assert!(
        store
            .request(
                "database.open",
                json!({"path":hard,"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
    let folder = tempfile::tempdir().unwrap();
    symlink(
        root.path().join("missing"),
        folder.path().join(".pts-project.json"),
    )
    .unwrap();
    assert!(
        store
            .request(
                "projects.connect",
                json!({"path":folder.path(),"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
}
#[test]
fn dashboard_sections_filters_and_pagination_use_database_snapshot() {
    let (_root, store, id) = fixture();
    let due = create(&store, &id, "Due");
    update(&store,&due,json!({"due":{"kind":"date","date":"2026-12-08"},"planned_on":"2026-12-07","status":"waiting"})).unwrap();
    let plan = create(&store, &id, "Plan");
    update(&store, &plan, json!({"planned_on":"2026-12-07"})).unwrap();
    let future = create(&store, &id, "Future");
    update(&store, &future, json!({"planned_on":"2027-01-07"})).unwrap();
    create(&store, &id, "Undated");
    let today = store
        .request(
            "dashboard.get",
            json!({"date":"2026-12-08","timezone":"Asia/Yekaterinburg"}),
        )
        .unwrap();
    assert_eq!(today["total"], 2);
    assert_eq!(today["sections"][0]["key"], "due_today");
    assert_eq!(today["sections"][1]["key"], "planned");
    let upcoming = store
        .request(
            "dashboard.get",
            json!({"view":"upcoming","date":"2026-12-08","timezone":"Asia/Yekaterinburg"}),
        )
        .unwrap();
    assert_eq!(upcoming["total"], 1);
    assert_eq!(upcoming["sections"][0]["key"], "2027-01-07");
    let page = store
        .request("tasks.list", json!({"project_id":id,"limit":1}))
        .unwrap();
    create(&store, &id, "New");
    assert!(matches!(
        store
            .request(
                "tasks.list",
                json!({"project_id":id,"limit":1,"cursor":page["next_cursor"]})
            )
            .unwrap_err()
            .code,
        ErrorCode::CursorExpired
    ));
}

#[test]
fn readonly_database_can_be_read_and_exported_but_not_modified() {
    use std::os::unix::fs::PermissionsExt;
    // The HDD FUSE mount ignores chmod. Keep this permission-specific fixture
    // on the POSIX temporary filesystem even when other tests exercise FUSE.
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let store = Store::new(root.path()).unwrap();
    let id = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    let task = create(&store, &id, "Read only");
    let path = root.path().join("tasks.sqlite3");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert_eq!(list(&store, &id)["tasks"][0]["availability"], "read_only");
    assert_eq!(
        store
            .request("projects.get", json!({"project_id":id}))
            .unwrap()["availability"],
        "read_only"
    );
    assert!(matches!(
        update(&store, &task, json!({"title":"Forbidden"}))
            .unwrap_err()
            .code,
        ErrorCode::ReadOnly
    ));
    store
        .request(
            "database.export",
            json!({"path":root.path().join("writable-copy.sqlite3"),"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
#[test]
fn database_operation_retries_after_publish_and_lost_response_do_not_switch_back() {
    let (root, store, _) = fixture();
    let initial = store.request("database.get", json!({})).unwrap();
    let original_locator = fs::read(root.path().join("active-database.json")).unwrap();
    let created_path = root.path().join("other.sqlite3");
    let args = json!({"path":created_path,"request_id":Uuid::new_v4(),"expected_database":initial["context"]});
    let created = store.request("database.create", args.clone()).unwrap();
    assert_eq!(
        store.request("database.create", args.clone()).unwrap(),
        created
    );
    // Crash window: fully published owned file, but active pointer not yet committed.
    fs::write(root.path().join("active-database.json"), &original_locator).unwrap();
    assert_eq!(
        store.request("database.create", args.clone()).unwrap(),
        created
    );
    store.request("database.open",json!({"path":initial["path"],"request_id":Uuid::new_v4(),"expected_database":created["context"]})).unwrap();
    assert_eq!(store.request("database.create", args).unwrap(), created);
    assert_eq!(
        store.request("database.get", json!({})).unwrap()["path"],
        initial["path"]
    );
    assert!(store.request("database.create",json!({"path":root.path().join("stale.sqlite3"),"request_id":Uuid::new_v4(),"expected_database":created["context"]})).is_err());
    assert!(!root.path().join("stale.sqlite3").exists());
}
#[test]
fn failed_database_prepare_keeps_active_and_never_creates_target() {
    let (root, store, _) = fixture();
    let initial = store.request("database.get", json!({})).unwrap();
    fs::create_dir(root.path().join("database-operations.json")).unwrap();
    let target = root.path().join("no.sqlite3");
    assert!(
        store
            .request(
                "database.create",
                json!({"path":target,"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
    assert!(!target.exists());
    assert_eq!(store.request("database.get", json!({})).unwrap(), initial);
}
#[test]
fn deleted_parent_edit_copy_extensions_and_personal_links_are_safe() {
    let (_root, store, id) = fixture();
    let parent = create(&store, &id, "Parent");
    let child=store.request("tasks.create",json!({"project_id":id,"title":"Child","parent_task_id":parent["task"]["id"],"extensions":{"pts.requires_user":true,"custom":{"keep":42}},"request_id":Uuid::new_v4()})).unwrap();
    store.request("tasks.delete",json!({"project_id":id,"task_id":parent["task"]["id"],"expected_etag":parent["etag"],"request_id":Uuid::new_v4()})).unwrap();
    let updated = update(&store, &child, json!({"description":"Parent gone"})).unwrap();
    assert_eq!(updated["task"]["extensions"], child["task"]["extensions"]);
    assert_eq!(updated["task"]["parent_task_id"], parent["task"]["id"]);
    let copy=store.request("tasks.copy",json!({"project_id":id,"target_project_id":id,"task_id":updated["task"]["id"],"expected_etag":updated["etag"],"request_id":Uuid::new_v4()})).unwrap();
    assert!(copy["task"]["parent_task_id"].is_null());
    assert_eq!(copy["task"]["extensions"], child["task"]["extensions"]);
    assert_ne!(copy["task"]["id"], child["task"]["id"]);
    assert!(
        update(
            &store,
            &updated,
            json!({"extensions":{"pts.requires_user":"invalid"}})
        )
        .is_err()
    );
    let mut link_task: Task = decode(updated["task"].clone()).unwrap();
    link_task.file_links = vec![FileLink {
        path: "Cargo.toml".into(),
        label: String::new(),
    }];
    let (conn, _) = database::selected(store.root.as_path()).unwrap();
    assert!(SqlStore { conn: &conn }.validate_links(&link_task).is_err());
}
#[test]
fn external_sql_changes_refresh_etag_and_stale_mutations_do_not_overwrite() {
    let (root, store, id) = fixture();
    let initial = create(&store, &id, "Before");
    let conn = Connection::open(root.path().join("tasks.sqlite3")).unwrap();
    let mut changed = initial["task"].clone();
    changed["title"] = json!("External SQL");
    conn.execute(
        "UPDATE tasks SET json=?1 WHERE id=?2",
        params![
            serde_json::to_string(&changed).unwrap(),
            initial["task"]["id"].as_str().unwrap()
        ],
    )
    .unwrap();
    let current = list(&store, &id)["tasks"][0].clone();
    assert_ne!(current["etag"], initial["etag"]);
    assert!(matches!(
        update(&store, &initial, json!({"title":"stale"}))
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    assert_eq!(
        list(&store, &id)["tasks"][0]["task"]["title"],
        "External SQL"
    );
    let mut wrong = store
        .request("projects.get", json!({"project_id":id}))
        .unwrap()["project"]
        .clone();
    wrong["id"] = json!(Uuid::new_v4());
    conn.execute(
        "UPDATE projects SET json=?2 WHERE id=?1",
        params![id.as_str().unwrap(), serde_json::to_string(&wrong).unwrap()],
    )
    .unwrap();
    assert!(
        store
            .request("projects.get", json!({"project_id":id}))
            .is_err()
    );
}
#[test]
fn manual_order_rejects_membership_changes_and_cross_sections_without_losing_pages() {
    let (root, store, id) = fixture();
    let first = create(&store, &id, "First");
    let second = create(&store, &id, "Second");
    let third = create(&store, &id, "Third");
    let page = store
        .request("tasks.list", json!({"project_id":id,"limit":1}))
        .unwrap();
    let move_task = json!({"project_id":id,"task_id":third["task"]["id"],"target_task_id":first["task"]["id"],"placement":"before","expected_order_etag":page["order_etag"],"request_id":Uuid::new_v4()});
    store.request("tasks.reorder", move_task).unwrap();
    assert!(matches!(
        store
            .request(
                "tasks.list",
                json!({"project_id":id,"limit":1,"cursor":page["next_cursor"]})
            )
            .unwrap_err()
            .code,
        ErrorCode::CursorExpired
    ));
    let reopened = Store::new(root.path()).unwrap();
    let rows = list(&reopened, &id);
    assert_eq!(rows["tasks"].as_array().unwrap().len(), 3);
    assert_eq!(rows["tasks"][0]["task"]["id"], third["task"]["id"]);
    let stale = json!({"project_id":id,"task_id":first["task"]["id"],"target_task_id":second["task"]["id"],"placement":"after","expected_order_etag":rows["order_etag"],"request_id":Uuid::new_v4()});
    create(&reopened, &id, "New membership");
    assert!(matches!(
        reopened.request("tasks.reorder", stale).unwrap_err().code,
        ErrorCode::Conflict
    ));
    let done = update(
        &reopened,
        &second,
        json!({"status":"done","outcome":"Проверено"}),
    )
    .unwrap();
    let rows = list(&reopened, &id);
    assert_eq!(rows["tasks"][3]["task"]["id"], done["task"]["id"]);
    assert!(reopened.request("tasks.reorder",json!({"project_id":id,"task_id":first["task"]["id"],"target_task_id":done["task"]["id"],"placement":"before","expected_order_etag":rows["order_etag"],"request_id":Uuid::new_v4()})).is_err());
}

#[test]
fn explicit_locator_recovery_preserves_corruption_and_rejects_bad_candidate() {
    let (root, store, _) = fixture();
    let good = root.path().join("copy.sqlite3");
    store
        .request(
            "database.export",
            json!({"path":good,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let pointer = root.path().join("active-database.json");
    let damaged = b"{broken locator";
    fs::write(&pointer, damaged).unwrap();
    let bad = root.path().join("bad-file");
    fs::write(&bad, b"unrelated").unwrap();
    assert!(
        store
            .request(
                "database.open",
                json!({"path":bad,"request_id":Uuid::new_v4()})
            )
            .is_err()
    );
    assert_eq!(fs::read(&pointer).unwrap(), damaged);
    store
        .request(
            "database.open",
            json!({"path":good,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let backups = fs::read_dir(root.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("active-database-recovery-")
        })
        .collect::<Vec<_>>();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read(backups[0].path()).unwrap(), damaged);
    assert_eq!(
        store.request("database.get", json!({})).unwrap()["available"],
        true
    );
}
#[test]
fn instructions_library_access_is_owner_only_before_receipts() {
    let (root, _, _) = fixture();
    let agent = Store::new(root.path()).unwrap().for_caller("agent");
    assert!(matches!(
        agent
            .request(
                "instructions.apply",
                json!({"request_id":Uuid::new_v4(),"project_id":Uuid::new_v4()})
            )
            .unwrap_err()
            .code,
        ErrorCode::AccessDenied
    ));
}

#[test]
fn complete_files_publish_atomically_without_overwriting_files_or_symlinks() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let stage = root.path().join(".pts-test-stage");
    let target = root.path().join("target");
    fs::write(&stage, b"complete").unwrap();
    fs::write(&target, b"existing").unwrap();
    assert!(matches!(
        database::publish_new(&stage, &target).unwrap_err().code,
        ErrorCode::Conflict
    ));
    assert_eq!(fs::read(&target).unwrap(), b"existing");
    assert_eq!(fs::read(&stage).unwrap(), b"complete");
    let link = root.path().join("link");
    symlink(&target, &link).unwrap();
    assert!(database::publish_new(&stage, &link).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"existing");
    let published = root.path().join("published");
    database::publish_new(&stage, &published).unwrap();
    assert!(!stage.exists());
    assert_eq!(fs::read(&published).unwrap(), b"complete");
    assert_eq!(fs::metadata(&published).unwrap().nlink(), 1);
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let id = Uuid::new_v4();
    database::ensure_marker(&project, id).unwrap();
    database::ensure_marker(&project, id).unwrap();
    assert!(database::ensure_marker(&project, Uuid::new_v4()).is_err());
    assert_eq!(fs::read_dir(&project).unwrap().count(), 1);
}

#[test]
fn interrupted_fallback_recovers_only_the_recorded_owned_inode() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let stage = root.path().join(".pts-test-stage");
    let target = root.path().join("target");
    fs::write(&stage, b"complete").unwrap();
    database::publish_new_interrupted(&stage, &target).unwrap();
    assert_eq!(fs::metadata(&target).unwrap().nlink(), 2);
    assert_eq!(database::read_text(&target, 100).unwrap(), "complete");
    assert!(!stage.exists());
    assert_eq!(fs::metadata(&target).unwrap().nlink(), 1);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    let foreign = root.path().join("foreign");
    fs::hard_link(&target, &foreign).unwrap();
    assert!(database::read_text(&target, 100).is_err());
    assert!(foreign.exists());

    // A recorded source name replaced with an unrelated inode must never be
    // deleted to make another two-link target appear safe.
    let changed = root.path().join(".pts-changed-stage");
    let changed_target = root.path().join("changed-target");
    fs::write(&changed, b"first").unwrap();
    database::publish_new_interrupted(&changed, &changed_target).unwrap();
    fs::remove_file(&changed).unwrap();
    fs::write(&changed, b"replacement").unwrap();
    fs::hard_link(&changed_target, root.path().join("external-link")).unwrap();
    assert!(database::read_text(&changed_target, 100).is_err());
    assert_eq!(fs::read(changed).unwrap(), b"replacement");
}

#[test]
fn outcome_completion_copy_and_historical_receipts_survive_reopen() {
    let (root, store, personal) = fixture();
    let request =
        json!({"request_id":Uuid::new_v4(),"project_id":personal,"title":"Outcome compatibility"});
    let task = store.request("tasks.create", request.clone()).unwrap();
    let failed = update(&store, &task, json!({"status":"done"})).unwrap_err();
    assert!(matches!(failed.code, ErrorCode::ValidationError));
    let unchanged = store
        .request(
            "tasks.get",
            json!({"project_id":personal,"task_id":task["task"]["id"]}),
        )
        .unwrap();
    assert_eq!(unchanged["etag"], task["etag"]);
    let done = update(
        &store,
        &task,
        json!({"status":"done","outcome":"Verified result"}),
    )
    .unwrap();
    let reopened = Store::new(root.path()).unwrap();
    let saved = reopened
        .request(
            "tasks.get",
            json!({"project_id":personal,"task_id":task["task"]["id"]}),
        )
        .unwrap();
    assert_eq!(saved["task"]["outcome"], "Verified result");
    assert!(update(&reopened, &saved, json!({"outcome":" "})).is_err());
    let copied = reopened.request("tasks.copy", json!({"request_id":Uuid::new_v4(),"project_id":personal,"task_id":done["task"]["id"],"expected_etag":done["etag"],"target_project_id":personal})).unwrap();
    assert_eq!(copied["task"]["outcome"], "");
    assert_eq!(copied["task"]["status"], "todo");
    let opened = update(&reopened, &saved, json!({"status":"todo"})).unwrap();
    assert_eq!(opened["task"]["outcome"], "Verified result");

    // Simulate pre-0.6 SQLite rows/receipts exactly, including their raw etag.
    let (conn, _) = database::selected(root.path()).unwrap();
    let mut old = done["task"].clone();
    old.as_object_mut().unwrap().remove("outcome");
    let raw = serde_json::to_string(&old).unwrap();
    conn.execute(
        "UPDATE tasks SET json=?1,etag=?2 WHERE id=?3",
        params![raw, hash(raw.as_bytes()), old["id"].as_str().unwrap()],
    )
    .unwrap();
    let legacy = reopened
        .request(
            "tasks.get",
            json!({"project_id":personal,"task_id":old["id"]}),
        )
        .unwrap();
    assert_eq!(legacy["task"]["outcome"], "");
    let unchanged_raw: String = conn
        .query_row(
            "SELECT json FROM tasks WHERE id=?1",
            [old["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, unchanged_raw);
    let edited = update(&reopened, &legacy, json!({"description":"Edit old done"})).unwrap();
    assert_eq!(edited["task"]["status"], "done");
    let request_id = request["request_id"].as_str().unwrap();
    let (payload, result): (String, String) = conn
        .query_row(
            "SELECT payload,result FROM receipts WHERE request_id=?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mut payload: Value = serde_json::from_str(&payload).unwrap();
    payload.as_object_mut().unwrap().remove("outcome");
    let mut result: Value = serde_json::from_str(&result).unwrap();
    result["task"].as_object_mut().unwrap().remove("outcome");
    conn.execute(
        "UPDATE receipts SET payload=?1,result=?2 WHERE request_id=?3",
        params![payload.to_string(), result.to_string(), request_id],
    )
    .unwrap();
    let replay = reopened.request("tasks.create", request.clone()).unwrap();
    assert_eq!(replay["task"]["id"], task["task"]["id"]);
    assert_eq!(replay["task"]["outcome"], "");
    let mut changed_request = request;
    changed_request["outcome"] = json!("Different payload");
    assert!(matches!(
        reopened
            .request("tasks.create", changed_request)
            .unwrap_err()
            .code,
        ErrorCode::IdempotencyMismatch
    ));
}

#[test]
fn title_updates_preserve_spaces_in_storage_and_idempotency() {
    let (_root, store, id) = fixture();
    let task = create(&store, &id, "Original");
    let request_id = Uuid::new_v4();
    let input = json!({"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":request_id,"patch":{"title":"  Editing title  "}});
    let saved = store.request("tasks.update", input.clone()).unwrap();
    assert_eq!(saved["task"]["title"], "  Editing title  ");
    assert_eq!(
        list(&store, &id)["tasks"][0]["task"]["title"],
        "  Editing title  "
    );
    assert_eq!(store.request("tasks.update", input.clone()).unwrap(), saved);
    let mut different = input;
    different["patch"]["title"] = json!("Editing title");
    assert!(store.request("tasks.update", different).is_err());
    let trimmed = update(&store, &saved, json!({"title":"Editing title"})).unwrap();
    assert_eq!(trimmed["task"]["title"], "Editing title");
    for title in ["   ".to_owned(), format!(" {} ", "x".repeat(299))] {
        assert!(update(&store, &trimmed, json!({"title":title})).is_err());
    }
}

#[test]
fn recurring_completion_is_atomic_idempotent_and_hidden_from_general_views() {
    let (root, store, project) = fixture();
    let zone = chrono_tz::Asia::Yekaterinburg;
    let today = chrono::Utc::now().with_timezone(&zone).date_naive();
    let yesterday = today.pred_opt().unwrap().to_string();
    let tomorrow = today.succ_opt().unwrap().to_string();
    let checklist = json!([{"id":Uuid::new_v4(),"text":"Выполнено","done":true}]);
    let series = store.request("tasks.create", json!({
        "project_id":project,"title":"Повтор","request_id":Uuid::new_v4(),"checklist":checklist,
        "extensions":{"pts.recurrence":{"kind":"interval","every_days":1,"start_on":yesterday,"timezone":"Asia/Yekaterinburg"},
            "pts.planned_dates":[yesterday],"unrelated":"preserved"}
    })).unwrap();
    let change = json!({
        "project_id":project,"task_id":series["task"]["id"],"expected_etag":series["etag"],
        "request_id":Uuid::new_v4(),"patch":{"status":"done"}
    });
    let dashboard = |view, date| {
        store.request("dashboard.get", json!({
        "view":view,"timezone":"Asia/Yekaterinburg","date":date,"filters":{"include_done":true}
    })).unwrap()
    };
    assert_eq!(dashboard("today", today.to_string())["total"], 1);

    let (conn, _) = database::selected(root.path()).unwrap();
    conn.execute_batch("CREATE TEMP TRIGGER fail_completion BEFORE UPDATE ON main.tasks BEGIN SELECT RAISE(ABORT, 'try again'); END;").unwrap();
    {
        let tx = conn.unchecked_transaction().unwrap();
        let db = SqlStore { conn: &tx };
        assert!(db.update(decode(change.clone()).unwrap()).is_err());
        let uncommitted: u32 = tx
            .query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(uncommitted, 2);
    }
    assert_eq!(list(&store, &project)["tasks"].as_array().unwrap().len(), 1);

    let advanced = store.request("tasks.update", change.clone()).unwrap();
    assert_eq!(
        advanced,
        store.request("tasks.update", change.clone()).unwrap()
    );
    assert_eq!(advanced["task"]["status"], "todo");
    assert_eq!(advanced["task"]["planned_on"], tomorrow);
    assert_eq!(
        advanced["task"]["extensions"][PLANNED_DATES_KEY],
        json!([tomorrow])
    );
    assert_eq!(advanced["task"]["extensions"]["unrelated"], "preserved");
    assert_eq!(advanced["task"]["checklist"][0]["done"], false);
    assert!(advanced["task"]["completed_at"].is_null());
    assert_eq!(advanced["task"]["outcome"], "");
    let mut stale = change.clone();
    stale["request_id"] = json!(Uuid::new_v4());
    assert!(matches!(
        store.request("tasks.update", stale).unwrap_err().code,
        ErrorCode::Conflict
    ));
    let mut mismatch = change;
    mismatch["patch"]["outcome"] = json!("Another payload");
    assert!(matches!(
        store.request("tasks.update", mismatch).unwrap_err().code,
        ErrorCode::IdempotencyMismatch
    ));
    assert!(update(&store, &advanced, json!({"status":"done"})).is_err());
    assert_eq!(dashboard("today", today.to_string())["total"], 0);
    assert_eq!(dashboard("all", today.to_string())["total"], 0);
    assert_eq!(dashboard("upcoming", today.to_string())["total"], 1);
    assert_eq!(dashboard("all", tomorrow.clone())["total"], 1);
    assert_eq!(
        store
            .request("tasks.list", json!({"project_id":project}))
            .unwrap()["tasks"],
        json!([])
    );
    let future = store
        .request(
            "tasks.get",
            json!({"project_id":project,"task_id":series["task"]["id"]}),
        )
        .unwrap();
    assert_eq!(future["task"]["planned_on"], tomorrow);
    assert_eq!(
        store
            .request(
                "tasks.list",
                json!({"project_id":project,"statuses":["done"]})
            )
            .unwrap()["tasks"],
        json!([])
    );

    let reopened = Store::new(root.path()).unwrap();
    let all = list(&reopened, &project);
    let history = all["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task"]["status"] == "done")
        .unwrap();
    assert_eq!(all["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(
        history["task"]["extensions"][RECURRENCE_OCCURRENCE_KEY],
        json!({"series_id":series["task"]["id"],"scheduled_on":yesterday})
    );
    assert!(history["task"]["extensions"].get(RECURRENCE_KEY).is_none());
    assert!(history["task"]["parent_task_id"].is_null());
    assert_eq!(history["task"]["checklist"], checklist);
    assert!(matches!(
        update(&reopened, history, json!({"status":"todo"}))
            .unwrap_err()
            .code,
        ErrorCode::ReadOnly
    ));
    let amended = update(&reopened, &advanced, json!({"extensions":{
        "pts.recurrence":{"kind":"interval","every_days":1,"start_on":"2024-01-01","timezone":"Asia/Yekaterinburg"}
    }})).unwrap();
    assert_eq!(amended["task"]["planned_on"], tomorrow);
}
