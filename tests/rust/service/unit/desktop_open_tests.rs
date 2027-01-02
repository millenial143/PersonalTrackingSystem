use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn resolves_nearest_project_and_serializes_one_activation() {
    let host = tempfile::tempdir().unwrap();
    let root = host.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let paths = Paths::new(&root, true).unwrap();
    let store = pts_storage::Store::new(&root).unwrap();
    let database = access::database_context(&paths).unwrap();
    let parent = host.path().join("Проект с пробелами");
    let nested = parent.join("nested");
    let child = nested.join("src");
    let sibling = parent.with_file_name("Проект с пробелами-other");
    let alias = host.path().join("alias");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(&sibling).unwrap();
    symlink(&child, &alias).unwrap();
    for directory in [&parent, &nested] {
        store
            .request(
                "projects.connect",
                json!({"request_id": Uuid::new_v4(), "path": directory}),
            )
            .unwrap();
    }
    let mut slot = Activation::default();
    let mut send = |method, params| slot.request(&paths, method, params);
    let id = Uuid::new_v4();
    let args = json!({"id": id, "cwd": alias, "init": true});
    assert!(matches!(
        send(
            "desktop.open",
            json!({"id": id, "cwd": sibling, "init": false})
        )
        .unwrap_err()
        .code,
        ErrorCode::NotFound
    ));
    assert!(!sibling.join(".pts-project.json").exists());
    assert_eq!(
        send("desktop.open", args.clone()).unwrap()["connected"],
        false
    );
    assert_eq!(send("desktop.open", args).unwrap()["connected"], false);
    assert!(matches!(
        send(
            "desktop.open",
            json!({"id": Uuid::new_v4(), "cwd": sibling, "init": true})
        )
        .unwrap_err()
        .code,
        ErrorCode::Busy
    ));
    assert!(
        send("desktop.claim", json!({"database": "wrong"}))
            .unwrap()
            .is_null()
    );
    let claim = send("desktop.claim", json!({"database": database})).unwrap();
    let marker: Value =
        serde_json::from_slice(&fs::read(nested.join(".pts-project.json")).unwrap()).unwrap();
    assert_eq!(claim["project_id"], marker["project_id"]);
    assert_eq!(
        send("desktop.validate", json!({"id": id, "database": database})).unwrap(),
        true
    );
    assert!(
        send("desktop.claim", json!({"database": database}))
            .unwrap()
            .is_null()
    );
    assert_eq!(
        send("desktop.result", json!({"id": id})).unwrap(),
        "pending"
    );
    assert_eq!(
        send(
            "desktop.finish",
            json!({"id": id, "database": database, "opened": true})
        )
        .unwrap(),
        "opened"
    );
    assert!(matches!(
        send(
            "desktop.open",
            json!({"id": Uuid::new_v4(), "cwd": sibling, "init": true})
        )
        .unwrap_err()
        .code,
        ErrorCode::Busy
    ));
    assert_eq!(send("desktop.result", json!({"id": id})).unwrap(), "opened");
    let next = Uuid::new_v4();
    assert_eq!(
        send(
            "desktop.open",
            json!({"id": next, "cwd": sibling, "init": true})
        )
        .unwrap()["connected"],
        true
    );
    assert!(sibling.join(".pts-project.json").is_file());
    store.request("database.create", json!({"path": root.join("other.sqlite3"), "request_id": Uuid::new_v4(), "expected_database": database})).unwrap();
    assert_eq!(
        send("desktop.result", json!({"id": next})).unwrap(),
        "database_changed"
    );
    assert!(
        send("desktop.claim", json!({"database": database}))
            .unwrap()
            .is_null()
    );
}

#[test]
fn expired_claim_cannot_be_confirmed() {
    let host = tempfile::tempdir().unwrap();
    fs::set_permissions(host.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let paths = Paths::new(host.path(), true).unwrap();
    let id = Uuid::new_v4();
    let mut slot = Activation(Some(Ticket {
        id,
        cwd: host.path().into(),
        database: "db".into(),
        init: false,
        project_id: Uuid::new_v4(),
        deadline: Instant::now(),
        state: State::Claimed,
        result_read: false,
    }));
    assert_eq!(
        slot.request(
            &paths,
            "desktop.validate",
            json!({"id": id, "database": "db"})
        )
        .unwrap(),
        false
    );
    assert!(
        slot.request(
            &paths,
            "desktop.finish",
            json!({"id": id, "database": "db", "opened": true})
        )
        .is_err()
    );
    assert_eq!(
        slot.request(&paths, "desktop.result", json!({"id": id}))
            .unwrap(),
        "expired"
    );
}
