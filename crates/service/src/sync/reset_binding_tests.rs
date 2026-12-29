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

#[test]
fn automatic_exchange_waits_for_real_ack_and_keeps_stale_server_protection() {
    let mut f = Fixture::new();
    f.task("Автоматическая отправка");
    let server = f.settings.server_id.unwrap();
    let pending = f.prepare(server);
    let result = snapshot(server, &pending);
    let (origin, handle) = peer(vec![
        ("GET /v1/snapshot", json!(f.empty(server))),
        ("POST /v1/sync", json!(result)),
        ("GET /v1/info", json!({"capabilities":{}})),
    ]);
    f.connect(origin);
    let response = f.request("automatic", json!({})).unwrap();
    assert_eq!(response["skipped"], false);
    assert_eq!(response["database"]["conflicts"], 0);
    let requests = handle.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0], pending.request);

    // A changed server UUID must never receive local data automatically.
    let (origin, handle) = peer(vec![("GET /v1/snapshot", json!(f.empty(Uuid::new_v4())))]);
    f.connect(origin);
    assert!(matches!(
        f.request("automatic", json!({})).unwrap_err().code,
        ErrorCode::Conflict
    ));
    assert!(handle.join().unwrap().is_empty());
}

#[test]
fn automatic_retry_reuses_durable_pending_after_a_lost_acknowledgement() {
    let mut f = Fixture::new();
    f.task("Повтор без потери данных");
    let server = f.settings.server_id.unwrap();
    let (origin, handle) = peer(vec![
        ("GET /v1/snapshot", json!(f.empty(server))),
        ("POST /v1/sync", json!({"disconnect":true})),
    ]);
    f.connect(origin);
    assert!(f.request("automatic", json!({})).is_err());
    let original = handle.join().unwrap().remove(0);
    let pending = f.prepare(server);
    assert_eq!(pending.request, original);
    let (origin, handle) = peer(vec![
        ("GET /v1/snapshot", json!(f.empty(server))),
        ("POST /v1/sync", json!(snapshot(server, &pending))),
        ("GET /v1/info", json!({"capabilities":{}})),
    ]);
    f.connect(origin);
    assert_eq!(f.request("automatic", json!({})).unwrap()["skipped"], false);
    assert_eq!(handle.join().unwrap()[0], original);
}

#[test]
fn periodic_sync_downloads_diary_and_leaves_local_deletion_unconfirmed() {
    let mut f = Fixture::new();
    let server = f.settings.server_id.unwrap();
    let result = snapshot(server, &f.prepare(server));
    let info = json!({"capabilities":{}});
    let old_id = "00000000-0000-4000-8000-000000000001";
    let new_id = "00000000-0000-4000-8000-000000000002";
    let document = |id, name| {
        let body = format!("---\npts_file_id: {id}\n---\n\nSynthetic note\n");
        json!({
            "file": {
                "id": id, "recording_id": id, "kind": "diary", "name": name,
                "revision": 1, "sha256": pts_storage::hash(body.as_bytes()),
                "deleted": false, "updated_at": "2026-01-01T00:00:00Z"
            },
            "text": body
        })
    };
    let old = document(old_id, "old.md");
    let new = document(new_id, "new.md");
    let (origin, handle) = peer_with_timeout(
        vec![
            ("GET /v1/snapshot", json!(f.empty(server))),
            ("POST /v1/sync", json!(result)),
            ("GET /v1/info", info.clone()),
            ("GET /v1/snapshot", json!(result)),
            ("GET /v1/info", info.clone()),
            ("GET /v1/diary/files", json!({"files":[old["file"]]})),
            (
                "GET /v1/diary/files/00000000-0000-4000-8000-000000000001",
                old.clone(),
            ),
            ("GET /v1/snapshot", json!(result)),
            ("POST /v1/sync", json!(result)),
            ("GET /v1/info", info.clone()),
            ("GET /v1/snapshot", json!(result)),
            ("GET /v1/info", info),
            (
                "GET /v1/diary/files",
                json!({"files":[old["file"],new["file"]]}),
            ),
            (
                "GET /v1/diary/files/00000000-0000-4000-8000-000000000002",
                new.clone(),
            ),
        ],
        Duration::from_secs(45),
    );
    f.connect(origin);
    let folder = f.dir.path().canonicalize().unwrap().join("diary");
    fs::create_dir(&folder).unwrap();
    f.settings.diary_folder = folder.to_str().unwrap().into();
    write_json(&f.dir.path().join("sync-settings.json"), &f.settings).unwrap();
    let manifest = f.dir.path().join(format!(
        "sync-diary-{}.json",
        pts_storage::hash(format!("{server}:{}", folder.display()).as_bytes())
    ));

    let scheduler = automatic::Scheduler::start(f.dir.path().to_owned());
    let wait_for_entry = |id: &str, budget: Duration| {
        let deadline = Instant::now() + budget;
        loop {
            if let Ok(contents) = read_json::<Value>(&manifest)
                && contents["entries"].get(id).is_some()
            {
                return contents;
            }
            assert!(Instant::now() < deadline, "Missing diary entry {id}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    wait_for_entry(old_id, Duration::from_secs(5));
    assert_eq!(
        fs::read_to_string(folder.join("old.md")).unwrap(),
        old["text"].as_str().unwrap()
    );
    fs::remove_file(folder.join("old.md")).unwrap();
    let manifest = wait_for_entry(new_id, Duration::from_secs(45));
    drop(scheduler);

    assert_eq!(
        fs::read_to_string(folder.join("new.md")).unwrap(),
        new["text"].as_str().unwrap()
    );
    assert!(!folder.join("old.md").exists());
    assert_eq!(manifest["entries"][old_id]["remote"]["deleted"], false);
    assert_eq!(manifest["pending"], json!({}));
    assert_eq!(handle.join().unwrap().len(), 2);
}

#[test]
fn daemon_syncs_startup_and_debounced_owner_and_mcp_writes_without_blocking_rpc() {
    use std::os::unix::fs::PermissionsExt;
    use std::{
        collections::BTreeMap,
        io::{BufRead, BufReader},
        sync::mpsc,
    };
    let mut f = Fixture::new();
    fs::set_permissions(f.dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let id = f.settings.server_id.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    f.connect(format!("http://{}", listener.local_addr().unwrap()));
    let (sent, received) = mpsc::channel();
    let remote = thread::spawn(move || {
        let mut current = Snapshot {
            server_id: id,
            database_id: None,
            personal_project_id: None,
            revision: 0,
            records: vec![],
            ..Snapshot::default()
        };
        let mut records = BTreeMap::new();
        for _ in 0..6 {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "background request missing");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut route = String::new();
            reader.read_line(&mut route).unwrap();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse::<usize>().unwrap();
                }
            }
            if route.starts_with("GET /v1/info ") {
                let body = r#"{"capabilities":{}}"#;
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
                continue;
            }
            if route.starts_with("POST /v1/sync ") {
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                current.database_id = serde_json::from_value(body["database_id"].clone()).unwrap();
                current.personal_project_id =
                    serde_json::from_value(body["personal_project_id"].clone()).unwrap();
                for change in body["changes"].as_array().unwrap() {
                    current.revision += 1;
                    let row = storage::Record {
                        kind: change["kind"].as_str().unwrap().into(),
                        id: change["id"].as_str().unwrap().into(),
                        revision: current.revision,
                        value: change["value"].clone(),
                        deleted: false,
                    };
                    records.insert(row.key(), row);
                }
                current.records = records.values().cloned().collect();
                // Deliberately hold the POST open: local writer must remain usable.
                sent.send(body).unwrap();
                thread::sleep(Duration::from_millis(150));
            } else {
                assert!(route.starts_with("GET /v1/snapshot "));
            }
            let body = serde_json::to_string(&current).unwrap();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let root = f.dir.path().to_owned();
    let daemon_root = root.clone();
    let daemon = thread::spawn(move || crate::serve(&daemon_root));
    struct Stop(PathBuf);
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = crate::stop_service(&self.0);
        }
    }
    let stop = Stop(root.clone());
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Err(error) = crate::get_status(&root) {
        if daemon.is_finished() {
            panic!(
                "test daemon exited before readiness: {:?}; status: {error}",
                daemon.join().unwrap()
            );
        }
        assert!(Instant::now() < deadline, "test daemon readiness: {error}");
        thread::sleep(Duration::from_millis(5));
    }
    let initial = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!initial["changes"].as_array().unwrap().is_empty());
    let projects = crate::tracker_request(&root, "projects.list", json!({})).unwrap();
    let project = projects["personal_project_id"].clone();
    let profile = crate::tracker_request(&root,"access.create",json!({"request_id":Uuid::new_v4(),"name":"auto-sync test","project_ids":[project],"write":true,"project_context":false})).unwrap();
    let start = Instant::now();
    let owner = crate::tracker_request(
        &root,
        "tasks.create",
        json!({"project_id":project,"title":"Owner debounce","request_id":Uuid::new_v4()}),
    )
    .unwrap();
    let agent = crate::profile_request(
        &root,
        profile["profile"]["id"].as_str().unwrap(),
        "tasks.create",
        json!({"project_id":project,"title":"MCP debounce","request_id":Uuid::new_v4()}),
    )
    .unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "RPC blocked by sync HTTP"
    );
    let changed = received.recv_timeout(Duration::from_secs(6)).unwrap();
    let changes = changed["changes"].as_array().unwrap();
    for task in [&owner, &agent] {
        let wanted = format!(
            "{}/{}",
            project.as_str().unwrap(),
            task["task"]["id"].as_str().unwrap()
        );
        assert!(
            changes
                .iter()
                .any(|row| row["kind"] == "task" && row["id"] == wanted)
        );
    }
    remote.join().unwrap();
    drop(stop);
    daemon.join().unwrap().unwrap();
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
            automatic_paused: false,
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
            ..Snapshot::default()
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
        ..Snapshot::default()
    }
}

// Scripted loopback peer: no real server, user database, token, or live transfer.
fn peer(script: Vec<(&'static str, Value)>) -> (String, thread::JoinHandle<Vec<Value>>) {
    peer_with_timeout(script, Duration::from_secs(5))
}

fn peer_with_timeout(
    script: Vec<(&'static str, Value)>,
    timeout: Duration,
) -> (String, thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut payloads = vec![];
        for (expected, response) in script {
            let deadline = Instant::now() + timeout;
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
                    if expected == "POST /v1/sync" {
                        assert!(header.lines().any(|line| {
                            line.split_once(':').is_some_and(|(key, value)| {
                                key.eq_ignore_ascii_case("x-pts-recurrence-fence")
                                    && value.trim() == "1"
                            })
                        }));
                    }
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
            if response == json!({"disconnect":true}) {
                continue;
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
    expected["automatic_paused"] = json!(true);

    let result = f.request("reset_binding", f.reset_params()).unwrap();
    assert_eq!(result["server_id"], Value::Null);
    assert_eq!(result["has_token"], true);
    assert!(result.get("token").is_none());
    assert_eq!(
        f.request("automatic", json!({})).unwrap()["reason"],
        "binding_reset"
    );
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
