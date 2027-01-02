//! Real official-SDK client -> stdio subprocess -> authenticated local service.
//! Set PTS_MCP_TEST_APP to an absolute AppImage path to exercise the package.
use pts_service::{ensure_service, get_status, stop_service, tracker_request};
use rmcp::{
    RoleClient, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, Implementation,
        ProtocolVersion,
    },
    service::RunningService,
    transport::TokioChildProcess,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

type Client = RunningService<RoleClient, ClientConfig>;
struct Fixture {
    root: tempfile::TempDir,
    _data_root: tempfile::TempDir,
    data: PathBuf,
    app: PathBuf,
    project: Value,
    other: Value,
    personal: Value,
}
impl Fixture {
    fn new() -> Self {
        let root = match std::env::var_os("PTS_MCP_TEST_PROJECT_BASE") {
            Some(base) => tempfile::tempdir_in(base).unwrap(),
            None => tempfile::tempdir().unwrap(),
        };
        let data_root = tempfile::tempdir().unwrap();
        let data = data_root.path().join("данные MCP с пробелами");
        let app = std::env::var_os("PTS_MCP_TEST_APP")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pts")));
        ensure_service(&app, &data).unwrap();
        let personal =
            tracker_request(&data, "projects.list", json!({})).unwrap()["personal_project_id"]
                .clone();
        let project = connect(&data, &root.path().join("Проект агента"));
        let other = connect(&data, &root.path().join("Другой проект"));
        Self {
            root,
            _data_root: data_root,
            data,
            app,
            project,
            other,
            personal,
        }
    }
    fn owner(&self, method: &str, params: Value) -> Value {
        tracker_request(&self.data, method, params).unwrap()
    }
    fn profile(&self, projects: Vec<Value>, write: bool, context: bool) -> Value {
        self.owner("access.create", json!({"request_id":Uuid::new_v4(),"name":"MCP test","project_ids":projects,"write":write,"project_context":context}))
    }
    fn stop(&self) {
        stop_service(&self.data).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while get_status(&self.data).is_ok() {
            assert!(Instant::now() < deadline, "service failed to stop");
            thread::sleep(Duration::from_millis(10));
        }
    }
    async fn client(&self, profile: &Value, version: ProtocolVersion) -> (Client, u32) {
        let mut command = tokio::process::Command::new(&self.app);
        command
            .arg("--pts-cli")
            .arg("mcp")
            .arg("--data-dir")
            .arg(&self.data)
            .arg("--profile")
            .arg(profile["profile"]["id"].as_str().unwrap());
        let transport = TokioChildProcess::new(command).unwrap();
        let pid = transport.id().unwrap();
        let config = ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("pts-acceptance", "1"),
        )
        .with_protocol_version(version);
        let client = tokio::time::timeout(Duration::from_secs(20), config.serve(transport))
            .await
            .unwrap()
            .unwrap();
        (client, pid)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = stop_service(&self.data);
    }
}
fn connect(data: &Path, path: &Path) -> Value {
    fs::create_dir(path).unwrap();
    tracker_request(
        data,
        "projects.connect",
        json!({"request_id":Uuid::new_v4(),"path":path}),
    )
    .unwrap()["project_id"]
        .clone()
}
async fn call(client: &Client, name: &'static str, params: Value) -> CallToolResult {
    tokio::time::timeout(
        Duration::from_secs(20),
        client.call_tool(
            CallToolRequestParams::new(name).with_arguments(params.as_object().unwrap().clone()),
        ),
    )
    .await
    .unwrap()
    .unwrap()
}
fn success(result: CallToolResult) -> Value {
    assert_eq!(result.is_error, Some(false), "{result:?}");
    assert!(!result.content.is_empty());
    result.structured_content.expect("structured result")
}
fn denied(result: CallToolResult) -> Value {
    assert_eq!(result.is_error, Some(true), "{result:?}");
    let value = result.structured_content.expect("structured error");
    assert_eq!(value["code"], "ACCESS_DENIED");
    value
}
fn mutation(task: &Value) -> Value {
    json!({"request_id":Uuid::new_v4(),"project_id":task["task"]["project_id"],"task_id":task["task"]["id"],"expected_etag":task["etag"]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_reorder_persists_without_task_edits_and_enforces_scope_before_replay() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone()], true, false);
    let readonly = f.profile(vec![f.project.clone()], false, false);
    for title in ["Первый шаг", "Второй шаг", "Третий шаг"] {
        f.owner(
            "tasks.create",
            json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":title}),
        );
    }
    let (writer, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let (reader, _) = f.client(&readonly, ProtocolVersion::V_2026_07_28).await;
    let tools = writer.list_all_tools().await.unwrap();
    let reorder_tool = tools.iter().find(|t| t.name == "pts_reorder_task").unwrap();
    assert_eq!(
        reorder_tool.annotations.as_ref().unwrap().read_only_hint,
        Some(false)
    );
    assert!(
        reorder_tool.input_schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("expected_order_etag"))
    );
    let list_params = json!({"project_id":f.project,"include_done":true});
    let before = success(call(&writer, "pts_list_tasks", list_params.clone()).await);
    assert!(before["order_etag"].is_string());
    let original = before["tasks"].as_array().unwrap().clone();
    let request = json!({
        "request_id":Uuid::new_v4(), "project_id":f.project,
        "task_id":original[2]["task"]["id"], "target_task_id":original[0]["task"]["id"],
        "placement":"before", "expected_order_etag":before["order_etag"]
    });
    denied(call(&reader, "pts_reorder_task", request.clone()).await);
    let mut unselected = request.clone();
    unselected["project_id"] = f.other.clone();
    denied(call(&writer, "pts_reorder_task", unselected).await);
    assert_eq!(
        success(call(&writer, "pts_list_tasks", list_params.clone()).await),
        before
    );
    let saved = success(call(&writer, "pts_reorder_task", request.clone()).await);
    assert_eq!(saved["project_id"], f.project);
    assert_ne!(saved["order_etag"], before["order_etag"]);
    assert_eq!(
        success(call(&writer, "pts_reorder_task", request.clone()).await),
        saved
    );
    let expected = vec![
        original[2].clone(),
        original[0].clone(),
        original[1].clone(),
    ];
    let after = success(call(&writer, "pts_list_tasks", list_params.clone()).await);
    // Entire TaskViews, including the task etag and content, remain unchanged.
    assert_eq!(after["tasks"], json!(expected));
    assert_eq!(after["order_etag"], saved["order_etag"]);
    let mut stale = request.clone();
    stale["request_id"] = json!(Uuid::new_v4());
    let conflict = call(&writer, "pts_reorder_task", stale).await;
    assert_eq!(conflict.is_error, Some(true));
    assert_eq!(conflict.structured_content.unwrap()["code"], "CONFLICT");
    reader.cancel().await.unwrap();
    writer.cancel().await.unwrap();
    f.stop();
    let (restarted, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let restored = success(call(&restarted, "pts_list_tasks", list_params).await);
    assert_eq!(restored["tasks"], json!(expected));
    assert_eq!(restored["order_etag"], saved["order_etag"]);
    f.owner(
        "access.revoke",
        json!({"request_id":Uuid::new_v4(),"profile_id":profile["profile"]["id"],"expected_etag":profile["etag"]}),
    );
    // A committed idempotency receipt never grants access after revocation.
    denied(call(&restarted, "pts_reorder_task", request).await);
    restarted.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_stdio_full_task_lifecycle_filters_and_restart() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone(), f.other.clone()], true, true);
    f.stop(); // No GUI or running service: the bridge must bootstrap it.
    let (client, pid) = f.client(&profile, ProtocolVersion::V_2025_11_25).await;
    assert_eq!(
        client.peer_info().unwrap().protocol_version,
        ProtocolVersion::V_2025_11_25
    );
    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 11);
    assert!(tools.iter().all(|t| t.name.starts_with("pts_")));
    let create = json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"Подготовить релиз ✓","planned_on":"2026-11-30","tags":["Релиз"]});
    let task = success(call(&client, "pts_create_task", create.clone()).await);
    assert_eq!(
        success(call(&client, "pts_create_task", create).await),
        task
    );
    let mut update = mutation(&task);
    update["patch"] = json!({"description":"Подробности","priority":"high","status":"doing","due":{"kind":"date","date":"2026-12-05"},"checklist":[{"id":Uuid::new_v4(),"text":"Проверить","done":false}],"extensions":{"test":true}});
    let changed = success(call(&client, "pts_update_task", update).await);
    assert_eq!(changed["task"]["priority"], "high");
    assert_eq!(changed["task"]["description"], "Подробности");
    let found = success(call(&client,"pts_list_tasks",json!({"project_ids":[f.project],"query":"РЕЛИЗ","statuses":["doing"],"priorities":["high"],"tags":["релиз"]})).await);
    assert_eq!(found["tasks"].as_array().unwrap().len(), 1);
    let mut finish = mutation(&changed);
    finish["patch"] = json!({"status":"done","outcome":"Проверено","planned_on":null,"due":null});
    let done = success(call(&client, "pts_update_task", finish).await);
    assert!(done["task"]["due"].is_null());
    assert!(done["task"]["planned_on"].is_null());
    assert!(done["task"]["completed_at"].is_string());
    let deleted = success(call(&client, "pts_delete_task", mutation(&done)).await);
    assert!(deleted["task"]["deleted_at"].is_string());
    let list = success(
        call(
            &client,
            "pts_list_tasks",
            json!({"project_id":f.project,"include_done":true}),
        )
        .await,
    );
    assert!(list["tasks"].as_array().unwrap().is_empty());
    let restored = success(call(&client, "pts_restore_task", mutation(&deleted)).await);
    assert!(restored["task"]["deleted_at"].is_null());
    let mut copy = mutation(&restored);
    copy["target_project_id"] = f.other.clone();
    let copied = success(call(&client, "pts_copy_task", copy.clone()).await);
    assert_ne!(copied["task"]["id"], restored["task"]["id"]);
    assert_eq!(copied["task"]["project_id"], f.other);
    assert_eq!(success(call(&client, "pts_copy_task", copy).await), copied);
    let service_pid = get_status(&f.data).unwrap().service_pid;
    client.cancel().await.unwrap();
    // SDK closes stdin and waits for bridge exit; the detached writer survives.
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert_eq!(get_status(&f.data).unwrap().service_pid, service_pid);
    let saved = f.owner(
        "tasks.get",
        json!({"project_id":f.project,"task_id":done["task"]["id"]}),
    );
    assert_eq!(saved["task"], restored["task"]);
    f.stop();
    let (restarted, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let saved = success(
        call(
            &restarted,
            "pts_get_task",
            json!({"project_id":f.other,"task_id":copied["task"]["id"]}),
        )
        .await,
    );
    assert_eq!(saved["task"], copied["task"]);
    restarted.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_scope_readonly_conflict_redaction_and_live_revoke() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone()], true, false);
    let readonly = f.profile(vec![f.project.clone()], false, false);
    let personal_task = f.owner("tasks.create",json!({"request_id":Uuid::new_v4(),"project_id":f.personal,"title":"PRIVATE PERSONAL SENTINEL"}));
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let (reader, _) = f.client(&readonly, ProtocolVersion::V_2025_11_25).await;
    let projects = success(call(&client, "pts_list_projects", json!({})).await);
    assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
    let serialized = projects.to_string();
    assert!(!serialized.contains(f.personal.as_str().unwrap()));
    assert!(!serialized.contains(f.root.path().to_str().unwrap()));
    for denied_id in [f.personal.clone(), f.other.clone(), json!(Uuid::new_v4())] {
        let err = denied(call(&client, "pts_get_project", json!({"project_id":denied_id})).await);
        assert!(!err.to_string().contains(f.personal.as_str().unwrap()));
    }
    denied(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.personal,"task_id":personal_task["task"]["id"]}),
        )
        .await,
    );
    denied(
        call(
            &reader,
            "pts_create_task",
            json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"must not save"}),
        )
        .await,
    );
    let create = json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"visible","planned_on":"2026-11-30","extensions":{"diagnostics":["x",null,3],"canonical_path":"literal user data"}});
    let task = success(call(&client, "pts_create_task", create.clone()).await);
    let mut expected_extensions = create["extensions"].clone();
    expected_extensions["pts.from_agent"] = json!(true);
    assert_eq!(task["task"]["extensions"], expected_extensions);
    for method in ["pts_delete_task", "pts_restore_task"] {
        denied(call(&reader, method, mutation(&task)).await);
    }
    let mut denied_update = mutation(&task);
    denied_update["patch"] = json!({"title":"read-only must not write"});
    denied(call(&reader, "pts_update_task", denied_update).await);
    let mut denied_copy = mutation(&task);
    denied_copy["target_project_id"] = f.project.clone();
    denied(call(&reader, "pts_copy_task", denied_copy).await);
    assert!(
        client
            .call_tool(
                CallToolRequestParams::new("access.create").with_arguments(serde_json::Map::new())
            )
            .await
            .is_err()
    );
    let mut update = mutation(&task);
    update["patch"] = json!({"title":"owner changed"});
    f.owner("tasks.update", update);
    let mut stale = mutation(&task);
    stale["patch"] = json!({"title":"stale MCP"});
    let conflict = call(&client, "pts_update_task", stale).await;
    assert_eq!(conflict.is_error, Some(true));
    let conflict = conflict.structured_content.unwrap();
    assert_eq!(conflict["code"], "CONFLICT");
    assert!(
        !conflict
            .to_string()
            .contains(f.root.path().to_str().unwrap())
    );
    let dashboard = success(
        call(
            &client,
            "pts_get_dashboard",
            json!({"date":"2026-11-30","timezone":"Asia/Yekaterinburg"}),
        )
        .await,
    );
    assert!(!dashboard.to_string().contains("PRIVATE PERSONAL SENTINEL"));
    assert!(!dashboard.to_string().contains(f.personal.as_str().unwrap()));
    assert!(dashboard.to_string().contains("owner changed"));
    f.owner("access.revoke",json!({"request_id":Uuid::new_v4(),"profile_id":profile["profile"]["id"],"expected_etag":profile["etag"]}));
    // Same MCP connection and same request ID: a stored receipt cannot bypass revoke.
    denied(call(&client, "pts_create_task", create).await);
    denied(call(&client, "pts_list_projects", json!({})).await);
    client.cancel().await.unwrap();
    reader.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_two_clients_bootstrap_one_writer_and_isolate_request_ids() {
    let f = Fixture::new();
    let a = f.profile(vec![f.project.clone()], true, false);
    let b = f.profile(vec![f.project.clone()], true, false);
    f.stop();
    let ((a, _), (b, _)) = tokio::join!(
        f.client(&a, ProtocolVersion::V_2025_11_25),
        f.client(&b, ProtocolVersion::V_2025_11_25)
    );
    let pid = get_status(&f.data).unwrap().service_pid;
    let request = json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"same request, different callers"});
    let (first, second) = tokio::join!(
        call(&a, "pts_create_task", request.clone()),
        call(&b, "pts_create_task", request)
    );
    let first = success(first);
    let second = success(second);
    assert_ne!(first["task"]["id"], second["task"]["id"]);
    assert_eq!(get_status(&f.data).unwrap().service_pid, pid);
    let tasks = f.owner("tasks.list", json!({"project_id":f.project}));
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 2);
    a.cancel().await.unwrap();
    b.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_copy_removes_calendar_source_and_context_redacts_links() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone(), f.other.clone()], true, false);
    let path = f.root.path().join("Проект агента");
    fs::write(path.join("private-file.txt"), b"private file").unwrap();
    fs::write(
        f.root.path().join("Другой проект/private-file.txt"),
        b"destination file",
    )
    .unwrap();
    let created = f.owner("tasks.create",json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"linked calendar task","file_links":[{"path":"private-file.txt","label":"file"}]}));
    let mut task = created["task"].clone();
    task["source"] = json!({"kind":"calendar_rule","key":"a".repeat(64),"source_id":Uuid::new_v4(),"rule_id":Uuid::new_v4(),"uid":"test-event","occurrence_key":"2026-11-30","start":"2026-11-30T09:00:00Z","end":"2026-11-30T10:00:00Z","timezone":"UTC","sync_state":"active","managed_fields":["title"],"last_applied_fields":{"title":"linked calendar task"},"last_applied_content_hash":"b".repeat(64),"detached":false});
    let info = f.owner("database.get", json!({}));
    let database = rusqlite::Connection::open(info["path"].as_str().unwrap()).unwrap();
    let raw = serde_json::to_string(&task).unwrap();
    database
        .execute(
            "UPDATE tasks SET json=?1,etag=?2 WHERE project_id=?3 AND id=?4",
            rusqlite::params![
                raw,
                pts_storage::hash(raw.as_bytes()),
                f.project.as_str().unwrap(),
                task["id"].as_str().unwrap()
            ],
        )
        .unwrap();
    let (client, _) = f.client(&profile, ProtocolVersion::V_2025_11_25).await;
    let visible = success(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":task["id"]}),
        )
        .await,
    );
    assert!(!visible.to_string().contains("private-file.txt"));
    let mut copy = mutation(&visible);
    copy["target_project_id"] = f.other.clone();
    let copied = success(call(&client, "pts_copy_task", copy).await);
    assert!(copied["task"]["source"].is_null());
    let stored = f.owner(
        "tasks.get",
        json!({"project_id":f.other,"task_id":copied["task"]["id"]}),
    );
    assert!(stored["task"]["source"].is_null());
    // A stale update returns current task but must apply the same redaction.
    let mut stale = mutation(&created);
    stale["patch"] = json!({"title":"stale"});
    let conflict = call(&client, "pts_update_task", stale).await;
    assert_eq!(
        conflict.structured_content.as_ref().unwrap()["code"],
        "CONFLICT"
    );
    assert!(
        !serde_json::to_string(&conflict)
            .unwrap()
            .contains("private-file.txt")
    );
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_nested_tasks_preserve_details_and_enforce_hierarchy_scope() {
    let f = Fixture::new();
    let writer = f.profile(vec![f.project.clone()], true, false);
    let readonly = f.profile(vec![f.project.clone()], false, false);
    let hidden = f.owner(
        "tasks.create",
        json!({
            "request_id": Uuid::new_v4(), "project_id": f.other,
            "title": "HIDDEN PARENT SENTINEL"
        }),
    );
    let (client, _) = f.client(&writer, ProtocolVersion::V_2025_11_25).await;
    let (reader, _) = f.client(&readonly, ProtocolVersion::V_2025_11_25).await;
    let tools = client.list_all_tools().await.unwrap();
    let create_tool = tools.iter().find(|t| t.name == "pts_create_task").unwrap();
    assert!(
        create_tool.input_schema["properties"]
            .get("parent_task_id")
            .is_some()
    );

    let parent = success(
        call(
            &client,
            "pts_create_task",
            json!({
                "request_id": Uuid::new_v4(), "project_id": f.project, "title": "Родитель"
            }),
        )
        .await,
    );
    let create_child = json!({
        "request_id": Uuid::new_v4(), "project_id": f.project,
        "parent_task_id": parent["task"]["id"], "title": "Подзадача",
        "description": "Описание с деталями\nВторая строка", "due": {"kind": "date", "date": "2026-12-20"}
    });
    let child = success(call(&client, "pts_create_task", create_child.clone()).await);
    assert_eq!(
        success(call(&client, "pts_create_task", create_child).await),
        child
    );
    assert_eq!(child["task"]["schema_version"], 2);
    assert_eq!(child["task"]["parent_task_id"], parent["task"]["id"]);
    assert_eq!(
        child["task"]["description"],
        "Описание с деталями\nВторая строка"
    );
    assert_eq!(child["task"]["due"]["date"], "2026-12-20");

    let grandchild = success(
        call(
            &client,
            "pts_create_task",
            json!({
                "request_id": Uuid::new_v4(), "project_id": f.project,
                "parent_task_id": child["task"]["id"], "title": "Третий уровень"
            }),
        )
        .await,
    );
    let mut cycle = mutation(&parent);
    cycle["patch"] = json!({"parent_task_id": grandchild["task"]["id"]});
    let rejected = call(&client, "pts_update_task", cycle).await;
    assert_eq!(rejected.is_error, Some(true));
    assert_eq!(
        rejected.structured_content.unwrap()["code"],
        "VALIDATION_ERROR"
    );

    let mut cross_project = mutation(&child);
    cross_project["patch"] = json!({"parent_task_id": hidden["task"]["id"]});
    let rejected = call(&client, "pts_update_task", cross_project).await;
    assert_eq!(rejected.is_error, Some(true));
    let serialized = serde_json::to_string(&rejected).unwrap();
    assert!(!serialized.contains("HIDDEN PARENT SENTINEL"));
    assert!(!serialized.contains(f.root.path().to_str().unwrap()));
    assert_eq!(
        f.owner(
            "tasks.get",
            json!({"project_id":f.project,"task_id":child["task"]["id"]})
        )["etag"],
        child["etag"]
    );

    let mut reparent = mutation(&grandchild);
    reparent["patch"] = json!({"parent_task_id": parent["task"]["id"]});
    denied(call(&reader, "pts_update_task", reparent.clone()).await);
    let reparented = success(call(&client, "pts_update_task", reparent).await);
    assert_eq!(reparented["task"]["parent_task_id"], parent["task"]["id"]);

    let mut complete = mutation(&parent);
    complete["patch"] = json!({"status":"done","outcome":"Проверено"});
    let completed = success(call(&client, "pts_update_task", complete).await);
    assert_eq!(completed["task"]["status"], "done");
    let listed = success(
        call(
            &client,
            "pts_list_tasks",
            json!({"project_id":f.project,"include_done":true}),
        )
        .await,
    );
    assert_eq!(listed["tasks"].as_array().unwrap().len(), 3);
    let listed_child = listed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["task"]["id"] == child["task"]["id"])
        .unwrap();
    assert_eq!(listed_child["task"]["status"], "todo");
    assert_eq!(listed_child["task"]["parent_task_id"], parent["task"]["id"]);

    let mut detach = mutation(&child);
    detach["patch"] =
        json!({"parent_task_id": null, "due": null, "description": "Обновлённое описание"});
    let detached = success(call(&client, "pts_update_task", detach).await);
    assert!(detached["task"]["parent_task_id"].is_null());
    assert!(detached["task"]["due"].is_null());
    assert_eq!(detached["task"]["description"], "Обновлённое описание");

    client.cancel().await.unwrap();
    reader.cancel().await.unwrap();
    f.stop();
    let (restarted, _) = f.client(&writer, ProtocolVersion::V_2026_07_28).await;
    for task in [&detached, &reparented] {
        let saved = success(
            call(
                &restarted,
                "pts_get_task",
                json!({
                    "project_id": f.project, "task_id": task["task"]["id"]
                }),
            )
            .await,
        );
        assert_eq!(saved["task"], task["task"]);
    }
    restarted.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_user_task_marker_roundtrips_with_extensions_and_restart() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone(), f.other.clone()], true, false);
    let (client, _) = f.client(&profile, ProtocolVersion::V_2025_11_25).await;
    let tools = client.list_all_tools().await.unwrap();
    for name in [
        "pts_list_tasks",
        "pts_get_task",
        "pts_get_dashboard",
        "pts_create_task",
        "pts_update_task",
    ] {
        assert!(
            tools
                .iter()
                .find(|t| t.name == name)
                .unwrap()
                .description
                .as_ref()
                .unwrap()
                .contains("pts.requires_user")
        );
    }
    let extensions = json!({"pts.requires_user":true,"foreign":{"keep":[1,"value"]}});
    let task = success(
        call(
            &client,
            "pts_create_task",
            json!({
                "request_id":Uuid::new_v4(),"project_id":f.project,"title":"Подтвердить лично",
                "extensions":extensions
            }),
        )
        .await,
    );
    let mut expected_extensions = extensions;
    expected_extensions["pts.from_agent"] = json!(true);
    assert_eq!(task["task"]["extensions"], expected_extensions);
    assert_eq!(task["task"]["status"], "todo");
    let mut update = mutation(&task);
    update["patch"] = json!({"description":"Действие пользователя","status":"waiting"});
    let changed = success(call(&client, "pts_update_task", update).await);
    assert_eq!(changed["task"]["extensions"], expected_extensions);
    let listed = success(call(&client, "pts_list_tasks", json!({"project_id":f.project})).await);
    assert_eq!(
        listed["tasks"][0]["task"]["extensions"],
        expected_extensions
    );
    let mut copy = mutation(&changed);
    copy["target_project_id"] = f.other.clone();
    let copied = success(call(&client, "pts_copy_task", copy).await);
    assert_eq!(copied["task"]["extensions"], expected_extensions);
    client.cancel().await.unwrap();
    f.stop();
    let (restarted, _) = f.client(&profile, ProtocolVersion::V_2025_11_25).await;
    for view in [&changed, &copied] {
        let current = success(
            call(
                &restarted,
                "pts_get_task",
                json!({"project_id":view["task"]["project_id"],"task_id":view["task"]["id"]}),
            )
            .await,
        );
        assert_eq!(current["task"], view["task"]);
        assert_eq!(current["etag"], view["etag"]);
    }
    let mut clear = mutation(&changed);
    let mut kept = changed["task"]["extensions"].clone();
    kept["pts.requires_user"] = json!(false);
    clear["patch"] = json!({"extensions":kept});
    let cleared = success(call(&restarted, "pts_update_task", clear).await);
    assert_eq!(cleared["task"]["extensions"], kept);
    assert_eq!(cleared["task"]["status"], "waiting");
    restarted.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_dashboard_planning_survives_restart_and_all_filters_preserve_scope() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone(), f.personal.clone()], true, false);
    let due = json!({"kind":"date","date":"2026-12-01"});
    let project_task = f.owner("tasks.create", json!({"project_id":f.project,"request_id":Uuid::new_v4(),"title":"Project due","planned_on":"2026-11-30","due":due}));
    f.owner("tasks.create", json!({"project_id":f.personal,"request_id":Uuid::new_v4(),"title":"Personal planned","planned_on":"2026-12-01"}));
    let finished = f.owner("tasks.create", json!({"project_id":f.project,"request_id":Uuid::new_v4(),"title":"Completed visible only on request"}));
    let mut finish = mutation(&finished);
    finish["patch"] = json!({"status":"done","outcome":"Проверено"});
    f.owner("tasks.update", finish);
    f.owner("tasks.create", json!({"project_id":f.other,"request_id":Uuid::new_v4(),"title":"PRIVATE OUTSIDE SCOPE","planned_on":"2026-12-01"}));
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let today = success(
        call(
            &client,
            "pts_get_dashboard",
            json!({"timezone":"Asia/Yekaterinburg","date":"2026-12-01"}),
        )
        .await,
    );
    assert_eq!(today["total"], 2);
    assert_eq!(today["sections"][0]["key"], "due_today");
    assert_eq!(today["sections"][1]["key"], "planned");
    assert!(!today.to_string().contains("PRIVATE OUTSIDE SCOPE"));
    let mut update = mutation(&project_task);
    update["patch"] = json!({"planned_on":"2026-12-05"});
    let planned = success(call(&client, "pts_update_task", update).await);
    assert_eq!(planned["task"]["due"], due);
    assert_eq!(planned["task"]["planned_on"], "2026-12-05");
    client.cancel().await.unwrap();
    f.stop();
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let reopened = success(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":project_task["task"]["id"]}),
        )
        .await,
    );
    assert_eq!(reopened["task"]["planned_on"], "2026-12-05");
    assert_eq!(reopened["task"]["due"], due);
    let mut clear = mutation(&reopened);
    clear["patch"] = json!({"planned_on":null});
    let cleared = success(call(&client, "pts_update_task", clear).await);
    assert!(cleared["task"]["planned_on"].is_null());
    assert_eq!(cleared["task"]["due"], due);
    let all = success(call(&client, "pts_get_dashboard", json!({"view":"all","include_archived":true,"filters":{"statuses":["todo","doing","waiting","done","canceled"]}})).await);
    assert_eq!(all["total"], 3);
    assert!(!all.to_string().contains("PRIVATE OUTSIDE SCOPE"));
    assert!(!all.to_string().contains(f.other.as_str().unwrap()));
    denied(call(&client, "pts_get_dashboard", json!({"view":"all","include_archived":true,"project_ids":[f.other],"filters":{"include_done":true}})).await);
    // External edits to isolated database metadata model archived projects.
    let info = f.owner("database.get", json!({}));
    let database = rusqlite::Connection::open(info["path"].as_str().unwrap()).unwrap();
    let raw: String = database
        .query_row(
            "SELECT json FROM projects WHERE id=?1",
            [f.project.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    let mut project: Value = serde_json::from_str(&raw).unwrap();
    project["archived_at"] = json!("2026-12-01T00:00:00Z");
    database
        .execute(
            "UPDATE projects SET json=?1 WHERE id=?2",
            rusqlite::params![
                serde_json::to_string(&project).unwrap(),
                f.project.as_str().unwrap()
            ],
        )
        .unwrap();
    let hidden = success(
        call(
            &client,
            "pts_get_dashboard",
            json!({"view":"all","filters":{"include_done":true}}),
        )
        .await,
    );
    assert_eq!(hidden["total"], 1);
    let included = success(
        call(
            &client,
            "pts_get_dashboard",
            json!({"view":"all","include_archived":true,"filters":{"include_done":true}}),
        )
        .await,
    );
    assert_eq!(included["total"], 3);
    let mut forbidden = mutation(&cleared);
    forbidden["patch"] = json!({"planned_on":"2026-12-06"});
    let result = call(&client, "pts_update_task", forbidden).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.structured_content.unwrap()["code"], "READ_ONLY");
    client.cancel().await.unwrap();
    f.stop();
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let reopened = success(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":project_task["task"]["id"]}),
        )
        .await,
    );
    assert!(reopened["task"]["planned_on"].is_null());
    assert_eq!(reopened["task"]["due"], due);
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_database_switch_pins_profiles_and_rejects_stale_ui_context() {
    let f = Fixture::new();
    let first = f.owner("database.get", json!({}));
    let profile = f.profile(vec![f.project.clone()], true, false);
    let created = f.owner(
        "tasks.create",
        json!({"project_id":f.project,"request_id":Uuid::new_v4(),"title":"Portable original"}),
    );
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    // Existing installations predate per-database profile bindings.
    let profile_file = f.data.join("profiles.json");
    let mut legacy_profiles: Value =
        serde_json::from_slice(&fs::read(&profile_file).unwrap()).unwrap();
    legacy_profiles
        .as_object_mut()
        .unwrap()
        .remove("database_bindings");
    fs::write(&profile_file, serde_json::to_vec(&legacy_profiles).unwrap()).unwrap();
    let copy_path = f.root.path().join("portable copy.sqlite3");
    let copy = f.owner(
        "database.export",
        json!({"path":copy_path,"request_id":Uuid::new_v4(),"expected_database":first["context"]}),
    );
    assert_eq!(copy["database_id"], first["database_id"]);
    let open_request =
        json!({"path":copy_path,"request_id":Uuid::new_v4(),"expected_database":first["context"]});
    let opened = f.owner("database.open", open_request.clone());
    assert_eq!(f.owner("database.open", open_request), opened);
    assert_ne!(opened["context"], first["context"]);
    assert_eq!(opened["database_id"], first["database_id"]);
    denied(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":created["task"]["id"]}),
        )
        .await,
    );
    let denied_api = pts_service::profile_request(
        &f.data,
        profile["profile"]["id"].as_str().unwrap(),
        "instructions.status",
        json!({"project_id":f.project}),
    )
    .unwrap_err();
    assert_eq!(
        serde_json::to_value(denied_api.code).unwrap(),
        "ACCESS_DENIED"
    );
    let old_mutation = json!({"project_id":f.project,"task_id":created["task"]["id"],"expected_etag":created["etag"],"request_id":Uuid::new_v4(),"patch":{"title":"WRONG DATABASE"},"expected_database":first["context"]});
    let stale = pts_service::tracker_request(&f.data, "tasks.update", old_mutation).unwrap_err();
    assert_eq!(serde_json::to_value(stale.code).unwrap(), "CONFLICT");
    assert_eq!(
        f.owner(
            "tasks.get",
            json!({"project_id":f.project,"task_id":created["task"]["id"]})
        )["task"]["title"],
        "Portable original"
    );
    assert!(
        f.owner("access.list", json!({}))["profiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let fresh = f.profile(vec![f.project.clone()], true, false);
    let (fresh_client, _) = f.client(&fresh, ProtocolVersion::V_2026_07_28).await;
    success(
        call(
            &fresh_client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":created["task"]["id"]}),
        )
        .await,
    );
    f.owner("database.open",json!({"path":first["path"],"request_id":Uuid::new_v4(),"expected_database":opened["context"]}));
    success(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":created["task"]["id"]}),
        )
        .await,
    );
    denied(
        call(
            &fresh_client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":created["task"]["id"]}),
        )
        .await,
    );
    client.cancel().await.unwrap();
    fresh_client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_outcome_required_completion_reopen_copy_and_restart() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone()], true, false);
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let tools = client.list_all_tools().await.unwrap();
    let update_tool = tools.iter().find(|t| t.name == "pts_update_task").unwrap();
    assert!(
        update_tool
            .description
            .as_ref()
            .unwrap()
            .contains("outcome")
    );
    let task = success(
        call(
            &client,
            "pts_create_task",
            json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"Outcome MCP"}),
        )
        .await,
    );
    assert_eq!(task["task"]["outcome"], "");
    let mut invalid = mutation(&task);
    invalid["patch"] = json!({"status":"done","outcome":" \n"});
    let rejected = call(&client, "pts_update_task", invalid).await;
    assert_eq!(rejected.is_error, Some(true));
    assert_eq!(
        rejected.structured_content.unwrap()["code"],
        "VALIDATION_ERROR"
    );
    let mut complete = mutation(&task);
    complete["patch"] = json!({"status":"done","outcome":"Implemented and verified through MCP"});
    let done = success(call(&client, "pts_update_task", complete.clone()).await);
    assert_eq!(
        success(call(&client, "pts_update_task", complete).await),
        done
    );
    assert!(done["task"]["completed_at"].is_string());
    let mut erase = mutation(&done);
    erase["patch"] = json!({"outcome":""});
    assert_eq!(
        call(&client, "pts_update_task", erase).await.is_error,
        Some(true)
    );
    let mut copy = mutation(&done);
    copy["target_project_id"] = f.project.clone();
    let copied = success(call(&client, "pts_copy_task", copy).await);
    assert_eq!(copied["task"]["outcome"], "");
    let mut open = mutation(&done);
    open["patch"] = json!({"status":"todo"});
    let opened = success(call(&client, "pts_update_task", open).await);
    assert_eq!(opened["task"]["outcome"], done["task"]["outcome"]);
    assert!(opened["task"]["completed_at"].is_null());
    client.cancel().await.unwrap();
    f.stop();
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let restored = success(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":task["task"]["id"]}),
        )
        .await,
    );
    assert_eq!(restored["task"], opened["task"]);
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_recurring_completion_replays_and_keeps_history_out_of_active_list() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone()], true, false);
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let mut extensions = json!({
        "pts.recurrence": {
            "kind": "interval", "every_days": 1, "start_on": "2024-01-01", "timezone": "UTC"
        },
        "pts.from_agent": true,
        "custom": {"data": "", "retained": [1, null, "метка"]}
    });
    let limit = 16 * 1024;
    let padding = limit - serde_json::to_vec(&extensions).unwrap().len();
    extensions["custom"]["data"] = json!("x".repeat(padding));
    let mut input_extensions = extensions.as_object().unwrap().clone();
    input_extensions.remove("pts.from_agent");
    let series = success(
        call(
            &client,
            "pts_create_task",
            json!({
                "request_id": Uuid::new_v4(),
                "project_id": f.project,
                "title": "Recurring MCP",
                "extensions": input_extensions
            }),
        )
        .await,
    );
    assert_eq!(series["task"]["extensions"], extensions);
    assert_eq!(
        serde_json::to_vec(&series["task"]["extensions"])
            .unwrap()
            .len(),
        limit
    );
    let mut request = mutation(&series);
    request["patch"] = json!({"status":"done"});
    let advanced = success(call(&client, "pts_update_task", request.clone()).await);
    assert_eq!(advanced["task"]["id"], series["task"]["id"]);
    assert_eq!(advanced["task"]["status"], "todo");
    assert_eq!(advanced["task"]["extensions"], extensions);
    assert!(advanced["task"]["completed_at"].is_null());
    assert_eq!(
        success(call(&client, "pts_update_task", request).await),
        advanced
    );

    let active = success(call(&client, "pts_list_tasks", json!({"project_id":f.project})).await);
    assert_eq!(active["tasks"], json!([]));
    client.cancel().await.unwrap();
    f.stop();
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let full = success(
        call(
            &client,
            "pts_list_tasks",
            json!({"project_id":f.project,"include_done":true}),
        )
        .await,
    );
    let tasks = full["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    let history = tasks
        .iter()
        .find(|row| row["task"]["status"] == "done")
        .unwrap();
    assert_eq!(
        history["task"]["extensions"]["pts.recurrence_occurrence"],
        json!({"series_id":series["task"]["id"],"scheduled_on":"2024-01-01"})
    );
    assert_eq!(
        history["task"]["extensions"]["custom"],
        extensions["custom"]
    );
    assert_eq!(history["task"]["extensions"]["pts.from_agent"], true);
    assert!(
        serde_json::to_vec(&history["task"]["extensions"])
            .unwrap()
            .len()
            > limit
    );
    assert_eq!(history["task"]["outcome"], "");
    let completed =
        chrono::DateTime::parse_from_rfc3339(history["task"]["completed_at"].as_str().unwrap())
            .unwrap();
    let next = completed
        .with_timezone(&chrono::Utc)
        .date_naive()
        .succ_opt()
        .unwrap();
    assert_eq!(advanced["task"]["planned_on"], next.to_string());

    let fetched = success(
        call(
            &client,
            "pts_get_task",
            json!({"project_id":f.project,"task_id":series["task"]["id"]}),
        )
        .await,
    );
    assert_eq!(fetched["task"], advanced["task"]);
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sdk_agent_origin_marks_creation_replay_and_leaves_user_updates_unmarked() {
    let f = Fixture::new();
    let profile = f.profile(vec![f.project.clone()], true, false);
    let owner = f.owner(
        "tasks.create",
        json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"Создана пользователем"}),
    );
    assert!(owner["task"]["extensions"].get("pts.from_agent").is_none());
    let (client, _) = f.client(&profile, ProtocolVersion::V_2026_07_28).await;
    let input = json!({"request_id":Uuid::new_v4(),"project_id":f.project,"title":"Создана агентом","extensions":{"custom":42,"pts.planned_dates":["2026-12-01","2026-12-03"]}});
    let created = success(call(&client, "ltt_create_task", input.clone()).await);
    assert_eq!(created["task"]["extensions"]["pts.from_agent"], true);
    assert_eq!(created["task"]["extensions"]["custom"], 42);
    assert_eq!(
        success(call(&client, "pts_create_task", input).await),
        created
    );
    let mut update = mutation(&owner);
    update["patch"] = json!({"description":"Правка агентом"});
    let changed = success(call(&client, "pts_update_task", update).await);
    assert!(
        changed["task"]["extensions"]
            .get("pts.from_agent")
            .is_none()
    );
    let mut clear = mutation(&created);
    let mut flags = created["task"]["extensions"].clone();
    flags["pts.from_agent"] = json!(false);
    clear["patch"] = json!({"extensions":flags});
    let cleared = success(call(&client, "pts_update_task", clear).await);
    assert_eq!(cleared["task"]["extensions"]["pts.from_agent"], false);
    assert_eq!(
        cleared["task"]["extensions"]["pts.planned_dates"],
        created["task"]["extensions"]["pts.planned_dates"]
    );
    client.cancel().await.unwrap();
}
