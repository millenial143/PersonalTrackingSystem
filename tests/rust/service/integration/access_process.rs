use pts_service::{
    ensure_profile_service, ensure_service, get_status, profile_request, stop_service,
    tracker_request,
};
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, path::PathBuf, thread, time::Duration};
use uuid::Uuid;
struct Fixture {
    root: tempfile::TempDir,
    app: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = stop_service(self.root.path());
    }
}
#[test]
fn raw_profile_rpc_cannot_bypass_tool_allowlist_and_stale_socket_recovers() {
    let f = Fixture {
        root: tempfile::tempdir().unwrap(),
        app: PathBuf::from(env!("CARGO_BIN_EXE_pts")),
    };
    std::fs::set_permissions(f.root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    ensure_service(&f.app, f.root.path()).unwrap();
    let projects = tracker_request(f.root.path(), "projects.list", json!({})).unwrap();
    let id = projects["personal_project_id"].clone();
    let created = tracker_request(
        f.root.path(),
        "access.create",
        json!({"request_id":Uuid::new_v4(),"name":"limited","project_ids":[id],"write":true}),
    )
    .unwrap();
    let profile = created["profile"]["id"].as_str().unwrap();
    for method in [
        "system.stop",
        "system.info",
        "probe.write",
        "access.list",
        "access.create",
        "projects.connect",
    ] {
        let error = profile_request(f.root.path(), profile, method, json!({})).unwrap_err();
        assert_eq!(json!(error.code), "ACCESS_DENIED", "{method}");
    }
    assert!(get_status(f.root.path()).is_ok());
    let extensions = json!({"diagnostics":["x",null,3,{"path":"user path"}],"nested":{"canonical_path":"user content","file_links":["user link"]}});
    let task = profile_request(f.root.path(), profile, "tasks.create", json!({"project_id":id,"request_id":Uuid::new_v4(),"title":"Opaque extensions","extensions":extensions})).unwrap();
    assert_eq!(task["task"]["extensions"], extensions);
    let loaded = profile_request(
        f.root.path(),
        profile,
        "tasks.get",
        json!({"project_id":id,"task_id":task["task"]["id"]}),
    )
    .unwrap();
    assert_eq!(loaded["task"]["extensions"], extensions);
    let listed = profile_request(
        f.root.path(),
        profile,
        "tasks.list",
        json!({"project_id":id}),
    )
    .unwrap();
    assert_eq!(listed["tasks"][0]["task"]["extensions"], extensions);
    let pid = get_status(f.root.path()).unwrap().service_pid;
    // SAFETY: PID is the authenticated service started by this fixture.
    assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
    thread::sleep(Duration::from_millis(100));
    ensure_profile_service(&f.app, f.root.path(), profile).unwrap();
    let new_pid = get_status(f.root.path()).unwrap().service_pid;
    assert_ne!(pid, new_pid);
    assert!(profile_request(f.root.path(), profile, "projects.list", json!({})).is_ok());
    tracker_request(
        f.root.path(),
        "access.revoke",
        json!({"request_id":Uuid::new_v4(),"profile_id":profile,"expected_etag":created["etag"]}),
    )
    .unwrap();
    assert_eq!(
        json!(
            profile_request(f.root.path(), profile, "projects.list", json!({}))
                .unwrap_err()
                .code
        ),
        "ACCESS_DENIED"
    );
}
