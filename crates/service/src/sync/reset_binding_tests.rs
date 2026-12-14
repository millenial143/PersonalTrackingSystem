use super::*;
use std::{
    io::Write,
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    dir: tempfile::TempDir,
    store: pts_storage::Store,
    info: Value,
    settings: Settings,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = pts_storage::Store::new(dir.path()).unwrap();
        let info = store.request("database.get", json!({})).unwrap();
        let settings = Settings {
            origin: "https://unreachable.invalid".into(),
            token: "private-device-key".into(),
            ca_pem: "offline reset must not validate the CA".into(),
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().join("missing-diary").to_string_lossy().into(),
            allow_loopback_http: true,
        };
        write_json(&dir.path().join("sync-settings.json"), &settings).unwrap();
        Self {
            dir,
            store,
            info,
            settings,
        }
    }

    fn request(&self, method: &str, params: Value) -> Result<Value> {
        request(
            self.dir.path(),
            self.info["context"].as_str().unwrap(),
            method,
            params,
        )
    }

    fn reset_params(&self) -> Value {
        json!({"confirm":true,"expected_server_id":self.settings.server_id})
    }

    fn empty(&self, server_id: Uuid) -> Snapshot {
        Snapshot {
            server_id,
            database_id: None,
            personal_project_id: None,
            revision: 0,
            records: vec![],
            conflicts: vec![],
        }
    }

    fn prepare(&self, server_id: Uuid) -> storage::Pending {
        storage::prepare(
            self.dir.path(),
            self.info["context"].as_str().unwrap(),
            &self.empty(server_id),
        )
        .unwrap()
    }

    fn task(&self, title: &str) {
        let projects = self.store.request("projects.list", json!({})).unwrap();
        self.store.request("tasks.create", json!({"project_id":projects["personal_project_id"],"title":title,"request_id":Uuid::new_v4()})).unwrap();
    }

    fn connect(&mut self, origin: String) {
        self.settings.origin = origin;
        self.settings.ca_pem.clear();
        self.settings.diary_folder.clear();
        write_json(&self.dir.path().join("sync-settings.json"), &self.settings).unwrap();
    }
}

fn snapshot(server_id: Uuid, pending: &storage::Pending) -> Snapshot {
    Snapshot {
        server_id,
        database_id: Some(serde_json::from_value(pending.request["database_id"].clone()).unwrap()),
        personal_project_id: Some(
            serde_json::from_value(pending.request["personal_project_id"].clone()).unwrap(),
        ),
        revision: pending.captured.len() as u64,
        records: pending
            .captured
            .iter()
            .enumerate()
            .map(|(i, (key, value))| {
                let (kind, id) = key.split_once(':').unwrap();
                storage::Record {
                    kind: kind.into(),
                    id: id.into(),
                    revision: i as u64 + 1,
                    value: value.clone(),
                    deleted: false,
                }
            })
            .collect(),
        conflicts: vec![],
    }
}

// Scripted loopback peer: no real server, user database, token, or live transfer.
fn peer(script: Vec<(&'static str, Value)>) -> (String, thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut payloads = vec![];
        for (expected, response) in script {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "missing request {expected}");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = vec![];
            let (header_end, length) = loop {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&chunk[..count]);
                assert!(bytes.len() < 1024 * 1024);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    assert_eq!(
                        header.lines().next().unwrap(),
                        format!("{expected} HTTP/1.1")
                    );
                    let length = header
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    break (end + 4, length);
                }
            };
            while bytes.len() < header_end + length {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0);
                bytes.extend_from_slice(&chunk[..count]);
            }
            if length > 0 {
                payloads
                    .push(serde_json::from_slice(&bytes[header_end..header_end + length]).unwrap());
            }
            let body = serde_json::to_string(&response).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        }
        payloads
    });
    (origin, handle)
}

#[test]
fn reset_requires_explicit_confirmation_and_current_server_identity() {
    let f = Fixture::new();
    let before = fs::read(f.dir.path().join("sync-settings.json")).unwrap();
    for params in [
        json!({"expected_server_id":f.settings.server_id}),
        json!({"confirm":false,"expected_server_id":f.settings.server_id}),
        json!({"confirm":"true","expected_server_id":f.settings.server_id}),
        json!({"confirm":true}),
        json!({"confirm":true,"expected_server_id":"invalid"}),
    ] {
        assert!(matches!(
            f.request("reset_binding", params).unwrap_err().code,
            ErrorCode::ValidationError
        ));
        assert_eq!(
            fs::read(f.dir.path().join("sync-settings.json")).unwrap(),
            before
        );
    }
    assert!(matches!(
        f.request(
            "reset_binding",
            json!({"confirm":true,"expected_server_id":Uuid::new_v4()})
        )
        .unwrap_err()
        .code,
        ErrorCode::Conflict
    ));
    assert_eq!(
        fs::read(f.dir.path().join("sync-settings.json")).unwrap(),
        before
    );
}

#[test]
fn reset_is_offline_idempotent_and_preserves_settings_database_and_server_history() {
    let f = Fixture::new();
    f.task("Preserve local tasks and receipts");
    let old_id = f.settings.server_id.unwrap();
    let pending = f.prepare(old_id);
    let baseline = snapshot(old_id, &pending);
    storage::finish(
        f.dir.path(),
        f.info["context"].as_str().unwrap(),
        &pending,
        &baseline,
    )
    .unwrap();
    f.task("Pending change also stays local");
    let pending = f.prepare(old_id);
    assert!(!pending.request["changes"].as_array().unwrap().is_empty());
    let diary = f.dir.path().join(format!(
        "sync-diary-{}.json",
        pts_storage::hash(format!("{old_id}:{}", f.settings.diary_folder).as_bytes())
    ));
    fs::write(
        &diary,
        br#"{"entries":{},"pending":{"local":"receipt"},"conflicts":{}}"#,
    )
    .unwrap();
    let diary_before = fs::read(&diary).unwrap();
    let db_path = f.info["path"].as_str().unwrap();
    let db_before = fs::read(db_path).unwrap();
    let mut expected = serde_json::to_value(&f.settings).unwrap();
    expected["server_id"] = Value::Null;

    let result = f.request("reset_binding", f.reset_params()).unwrap();
    assert_eq!(result["server_id"], Value::Null);
    assert_eq!(result["has_token"], true);
    assert!(result.get("token").is_none());
    assert_eq!(
        serde_json::to_value(load(f.dir.path()).unwrap()).unwrap(),
        expected
    );
    assert_eq!(result, f.request("get", json!({})).unwrap());
    let settings_before_retry = fs::read(f.dir.path().join("sync-settings.json")).unwrap();
    assert_eq!(
        f.request("reset_binding", f.reset_params()).unwrap(),
        result
    );
    assert_eq!(
        fs::read(f.dir.path().join("sync-settings.json")).unwrap(),
        settings_before_retry
    );
    assert_eq!(fs::read(db_path).unwrap(), db_before);
    assert_eq!(fs::read(&diary).unwrap(), diary_before);
    assert_eq!(
        serde_json::to_value(f.prepare(old_id)).unwrap(),
        serde_json::to_value(pending).unwrap()
    );
}

#[test]
fn reset_rejects_stale_database_context_and_busy_sync() {
    let f = Fixture::new();
    let before = fs::read(f.dir.path().join("sync-settings.json")).unwrap();
    let lock = safe_open(&f.dir.path().join("sync-operation.lock"), true, false).unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        f.request("reset_binding", f.reset_params())
            .unwrap_err()
            .code,
        ErrorCode::Busy
    ));
    drop(lock);
    f.store.request("database.create", json!({"path":f.dir.path().join("another.sqlite3"),"request_id":Uuid::new_v4(),"expected_database":f.info["context"]})).unwrap();
    assert!(matches!(
        f.request("reset_binding", f.reset_params())
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    assert_eq!(
        fs::read(f.dir.path().join("sync-settings.json")).unwrap(),
        before
    );
}

#[test]
fn reset_allows_full_local_export_to_new_empty_server_and_rebinds() {
    let mut f = Fixture::new();
    f.task("Existing task already on old server");
    let old_id = f.settings.server_id.unwrap();
    let old_pending = f.prepare(old_id);
    storage::finish(
        f.dir.path(),
        f.info["context"].as_str().unwrap(),
        &old_pending,
        &snapshot(old_id, &old_pending),
    )
    .unwrap();
    f.task("Task created after moving server");
    let new_id = Uuid::new_v4();
    let expected = f.prepare(Uuid::new_v4());
    let empty = serde_json::to_value(f.empty(new_id)).unwrap();
    let result = serde_json::to_value(snapshot(new_id, &expected)).unwrap();
    let (origin, server) = peer(vec![
        ("GET /v1/snapshot", empty.clone()),
        ("GET /v1/snapshot", empty.clone()),
        ("GET /v1/snapshot", empty.clone()),
        ("GET /v1/snapshot", empty),
        ("POST /v1/sync", result),
    ]);
    f.connect(origin);
    for method in ["test", "database"] {
        assert!(matches!(
            f.request(method, json!({})).unwrap_err().code,
            ErrorCode::Conflict
        ));
    }
    assert_eq!(load(f.dir.path()).unwrap().server_id, Some(old_id));
    f.request("reset_binding", f.reset_params()).unwrap();
    assert_eq!(
        f.request("test", json!({})).unwrap()["server_id"],
        json!(new_id)
    );
    let synced = f.request("database", json!({})).unwrap();
    assert_eq!(synced["conflicts"], 0);
    assert_eq!(load(f.dir.path()).unwrap().server_id, Some(new_id));
    let payloads = server.join().unwrap();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0]["changes"], expected.request["changes"]);
    let exported = payloads[0]["changes"].as_array().unwrap();
    assert_eq!(
        exported.iter().filter(|row| row["kind"] == "task").count(),
        2
    );
    assert!(exported.iter().all(|row| row["base_revision"] == 0));
    // A stale retry cannot remove the newly established binding.
    assert!(matches!(
        f.request("reset_binding", f.reset_params())
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
}

#[test]
fn reset_does_not_allow_merging_a_different_nonempty_database() {
    let mut f = Fixture::new();
    f.task("Keep this local task");
    let other = Fixture::new();
    other.task("Foreign database task");
    let new_id = Uuid::new_v4();
    let foreign = snapshot(new_id, &other.prepare(new_id));
    let (origin, server) = peer(vec![(
        "GET /v1/snapshot",
        serde_json::to_value(foreign).unwrap(),
    )]);
    f.connect(origin);
    f.request("reset_binding", f.reset_params()).unwrap();
    let err = f.request("database", json!({})).unwrap_err();
    assert!(matches!(err.code, ErrorCode::Conflict));
    assert!(err.message.contains("другую базу"));
    assert!(server.join().unwrap().is_empty());
    assert_eq!(
        pts_storage::database_info(f.dir.path()).unwrap()["database_id"],
        f.info["database_id"]
    );
    let conn = rusqlite::Connection::open(f.info["path"].as_str().unwrap()).unwrap();
    let task: String = conn
        .query_row("SELECT json FROM tasks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&task).unwrap()["title"],
        "Keep this local task"
    );
}
