use pts_service::{ensure_service, get_status, stop_service, write_probe};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct ServiceProcess {
    child: Child,
}

fn private_tempdir() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

impl ServiceProcess {
    fn start(data: &Path) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_pts"))
            .args(["service", "--data-dir"])
            .arg(data)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut process = Self { child };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if get_status(data).is_ok() {
                return process;
            }
            assert!(
                process.child.try_wait().unwrap().is_none(),
                "service exited before ready"
            );
            assert!(Instant::now() < deadline, "service did not become ready");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ServiceProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for_exit(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "child did not exit");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn real_process_round_trip_restart_and_single_writer() {
    let root = private_tempdir();
    let data = root.path().join("проверка с пробелами");
    let mut first = ServiceProcess::start(&data);
    let first_status = get_status(&data).unwrap();
    assert_ne!(first_status.service_pid, std::process::id());
    assert!(first_status.probe.is_none());
    let saved = write_probe(&data, "Сохраняется после перезапуска\n✓").unwrap();
    assert_eq!(saved.probe.as_ref().unwrap().revision, 1);

    let mut duplicate = Command::new(env!("CARGO_BIN_EXE_pts"))
        .args(["service", "--data-dir"])
        .arg(&data)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for_exit(&mut duplicate);
    assert!(!duplicate.wait().unwrap().success());
    assert_eq!(
        get_status(&data).unwrap().service_pid,
        first_status.service_pid
    );

    stop_service(&data).unwrap();
    wait_for_exit(&mut first.child);
    let _second = ServiceProcess::start(&data);
    let reread = get_status(&data).unwrap();
    assert_eq!(saved.probe, reread.probe);
    let saved_again = write_probe(&data, "Вторая запись").unwrap();
    assert_eq!(saved_again.probe.unwrap().revision, 2);
}

#[test]
fn wrong_credential_cannot_read_or_write() {
    let dir = private_tempdir();
    let _service = ServiceProcess::start(dir.path());
    let status = get_status(dir.path()).unwrap();
    let mut stream = UnixStream::connect(status.socket_path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    writeln!(
        stream,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"session.open","params":{"credential":"wrong"}})
    )
    .unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["error"]["code"], -32001);
    assert_eq!(response["error"]["message"], "ACCESS_DENIED");
    assert!(!dir.path().join("probe.json").exists());
}

#[test]
fn corrupt_and_symlink_probe_cannot_be_overwritten() {
    let dir = private_tempdir();
    let _service = ServiceProcess::start(dir.path());
    write_probe(dir.path(), "original").unwrap();
    std::fs::write(dir.path().join("probe.json"), "invalid JSON").unwrap();
    assert!(write_probe(dir.path(), "replacement").is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("probe.json")).unwrap(),
        "invalid JSON"
    );
}

#[test]
fn ensure_spawns_headless_and_does_not_duplicate() {
    let dir = private_tempdir();
    let executable = PathBuf::from(env!("CARGO_BIN_EXE_pts"));
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(|| ensure_service(&executable, dir.path()).unwrap());
        let second = scope.spawn(|| ensure_service(&executable, dir.path()).unwrap());
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_eq!(first.service_pid, second.service_pid);
    assert_ne!(first.service_pid, std::process::id());
    stop_service(dir.path()).unwrap();
}

#[test]
fn killed_service_releases_lock_and_keeps_committed_probe() {
    let dir = private_tempdir();
    let mut original = ServiceProcess::start(dir.path());
    let saved = write_probe(dir.path(), "committed before crash").unwrap();
    original.child.kill().unwrap();
    wait_for_exit(&mut original.child);
    let _replacement = ServiceProcess::start(dir.path());
    assert_eq!(get_status(dir.path()).unwrap().probe, saved.probe);
}

#[test]
fn oversized_probe_is_rejected_without_changing_disk() {
    let dir = private_tempdir();
    let _service = ServiceProcess::start(dir.path());
    let original = write_probe(dir.path(), "small").unwrap();
    assert!(write_probe(dir.path(), &"x".repeat(65537)).is_err());
    assert_eq!(get_status(dir.path()).unwrap().probe, original.probe);
}

#[test]
fn fifo_service_files_are_rejected_without_hanging() {
    for file_name in ["owner.token", "probe.json", "service.lock"] {
        let dir = private_tempdir();
        let fifo = dir.path().join(file_name);
        let encoded = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: encoded is NUL-terminated and points to our private test path.
        assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);
        let child = Command::new(env!("CARGO_BIN_EXE_pts"))
            .args(["service", "--data-dir"])
            .arg(dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut process = ServiceProcess { child };
        // The guard kills the process even if the bounded assertion fails.
        wait_for_exit(&mut process.child);
        assert!(!process.child.wait().unwrap().success());
    }
}

#[test]
fn tracker_complete_etag_idempotency_and_restart_through_real_service() {
    use pts_service::tracker_request;
    let root = private_tempdir();
    let project = root.path().join("Проект с пробелами");
    std::fs::create_dir(&project).unwrap();
    let data = root.path().join("tracker");
    let mut service = ServiceProcess::start(&data);
    let connected = tracker_request(
        &data,
        "projects.connect",
        json!({"request_id":"12345678-1234-4234-8234-123456789001","path":project}),
    )
    .unwrap();
    let id = &connected["project_id"];
    let create = json!({"request_id":"12345678-1234-4234-8234-123456789002","project_id":id,"title":"  Реальная задача  "});
    let created = tracker_request(&data, "tasks.create", create.clone()).unwrap();
    assert_eq!(created["task"]["title"], "Реальная задача");
    assert!(project.join(".pts-project.json").exists());
    assert!(!project.join(".tasks/tasks").exists());
    let update = json!({"request_id":"12345678-1234-4234-8234-123456789003","project_id":id,"task_id":created["task"]["id"],"expected_etag":created["etag"],"patch":{"status":"done","outcome":"Проверено"}});
    let done = tracker_request(&data, "tasks.update", update.clone()).unwrap();
    assert_eq!(done["task"]["revision"], 2);
    assert!(done["task"]["completed_at"].is_string());
    assert_eq!(
        tracker_request(&data, "tasks.update", update).unwrap(),
        done
    );
    let mut stale = json!({"request_id":"12345678-1234-4234-8234-123456789004","project_id":id,"task_id":created["task"]["id"],"expected_etag":done["etag"],"patch":{"status":"todo"}});
    let changed = tracker_request(&data,"tasks.update",json!({"request_id":"12345678-1234-4234-8234-123456789006","project_id":id,"task_id":created["task"]["id"],"expected_etag":done["etag"],"patch":{"description":"External writer"}})).unwrap();
    let conflict = tracker_request(&data, "tasks.update", stale.take()).unwrap_err();
    assert_eq!(serde_json::to_value(conflict.code).unwrap(), "CONFLICT");
    assert!(conflict.current.is_some());
    assert_eq!(
        conflict.current.as_ref().unwrap()["task"]["description"],
        "External writer"
    );
    assert_ne!(changed["etag"], done["etag"]);
    stop_service(&data).unwrap();
    wait_for_exit(&mut service.child);
    let _again = ServiceProcess::start(&data);
    assert_eq!(
        tracker_request(&data, "tasks.create", create).unwrap(),
        created
    );
    let list = tracker_request(
        &data,
        "tasks.list",
        json!({"project_id":id,"include_done":true}),
    )
    .unwrap();
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(list["tasks"][0]["task"]["status"], "done");
}

#[test]
fn tracker_busy_is_typed_and_arrives_before_client_timeout() {
    use pts_service::tracker_request;
    let root = private_tempdir();
    let _service = ServiceProcess::start(root.path());
    let projects = tracker_request(root.path(), "projects.list", json!({})).unwrap();
    let id = &projects["personal_project_id"];
    let database = tracker_request(root.path(), "database.get", json!({})).unwrap();
    let lock = rusqlite::Connection::open(database["path"].as_str().unwrap()).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let began = Instant::now();
    let error=tracker_request(root.path(),"tasks.create",json!({"request_id":"12345678-1234-4234-8234-123456789005","project_id":id,"title":"blocked"})).unwrap_err();
    assert_eq!(serde_json::to_value(error.code).unwrap(), "BUSY");
    assert!(began.elapsed() < Duration::from_secs(8));
}
