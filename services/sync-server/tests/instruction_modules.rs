use pts_sync_server::{Shared, State, api, store};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

struct Server {
    _data: tempfile::TempDir,
    state: Shared,
    process: tokio::task::JoinHandle<()>,
    client: Client,
    origin: String,
    key: String,
    database: Uuid,
    personal: pts_domain::Project,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.process.abort();
    }
}

impl Server {
    async fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let state = State::open(data.path().into(), None).unwrap();
        let (_, key) = store::issue_key(&state.lock().unwrap(), "test", "desktop").unwrap();
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let application = api::router(state.clone());
        let process = tokio::spawn(async move { axum::serve(socket, application).await.unwrap() });
        Self {
            _data: data,
            state,
            process,
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap(),
            origin,
            key,
            database: Uuid::new_v4(),
            personal: pts_domain::Project::new("Личное".into()),
        }
    }

    fn request(&self, changes: Vec<Value>) -> Value {
        json!({
            "request_id": Uuid::new_v4(),
            "database_id": self.database,
            "personal_project_id": self.personal.id,
            "changes": changes,
        })
    }

    fn project(&self) -> Value {
        json!({
            "kind": "project", "id": self.personal.id, "base_revision": 0,
            "value": {"project": self.personal, "parent_project_id": null},
        })
    }

    async fn sync(&self, input: &Value, modules: bool) -> (StatusCode, Value) {
        let request = self
            .client
            .post(format!("{}/v1/sync", self.origin))
            .bearer_auth(&self.key)
            .header("X-PTS-Task-Move", "1")
            .json(input);
        let reply = if modules {
            request.header("X-PTS-Instruction-Modules", "1")
        } else {
            request
        }
        .send()
        .await
        .unwrap();
        (reply.status(), reply.json().await.unwrap())
    }

    async fn snapshot(&self, modules: bool) -> (StatusCode, Value) {
        let request = self
            .client
            .get(format!("{}/v1/snapshot", self.origin))
            .bearer_auth(&self.key)
            .header("X-PTS-Task-Move", "1");
        let reply = if modules {
            request.header("X-PTS-Instruction-Modules", "1")
        } else {
            request
        }
        .send()
        .await
        .unwrap();
        (reply.status(), reply.json().await.unwrap())
    }

    fn template_revision(&self) -> u64 {
        store::record(&self.state.lock().unwrap(), "template", "global")
            .unwrap()
            .unwrap()
            .revision
    }
}

fn template(revision: u64, value: Value) -> Value {
    json!({"kind":"template", "id":"global", "base_revision":revision, "value":value})
}

fn global(snapshot: &Value) -> &Value {
    &snapshot["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "template" && row["id"] == "global")
        .unwrap()["value"]
}

#[tokio::test]
async fn legacy_instruction_text_and_receipts_remain_exact() {
    let server = Server::start().await;
    let original = json!({"text":"First\r\n\r\nSecond  \r\n"});
    let request = server.request(vec![server.project(), template(0, original.clone())]);
    let first = server.sync(&request, false).await;
    assert_eq!(first.0, StatusCode::OK);
    let initial = server.snapshot(false).await;
    assert_eq!(initial.0, StatusCode::OK);
    assert_eq!(global(&initial.1), &original);
    let next = json!({"text":"Third  "});
    let update = server.request(vec![template(server.template_revision(), next.clone())]);
    let updated = server.sync(&update, false).await;
    assert_eq!(updated.0, StatusCode::OK);
    assert_eq!(global(&updated.1), &next);
    assert_eq!(server.sync(&request, false).await, first);
    assert_eq!(global(&server.snapshot(false).await.1), &next);
}

fn structured() -> Value {
    let ids = ["tracker-v1", "workflow-v1", "revisions-v1", "categories-v1"];
    let mut modules = ids
        .map(|id| json!({"kind":"builtin","id":id,"enabled":false}))
        .to_vec();
    modules.push(json!({
        "kind":"custom","id":Uuid::new_v4(),"title":"A saved module","enabled":false,
        "text":"Keep this unchecked text\r\nbyte for byte.  ",
    }));
    json!({"format":"modules/1","value":{"scope":"global","book":{"modules":modules}}})
}

fn with_floor(mut request: Value) -> Value {
    request["requires_instruction_modules"] = json!(true);
    request
}

#[tokio::test]
async fn structured_templates_gate_old_clients_and_survive_restore_and_tombstones() {
    let server = Server::start().await;
    let legacy = json!({"text":"Historical instructions\r\n"});
    let legacy_request = server.request(vec![server.project(), template(0, legacy.clone())]);
    let legacy_ack = server.sync(&legacy_request, false).await;
    assert_eq!(legacy_ack.0, StatusCode::OK);
    let stale_base = server.template_revision();
    let value = structured();

    let no_floor = server.request(vec![template(stale_base, value.clone())]);
    let missing_floor = server.sync(&no_floor, true).await;
    assert_eq!(missing_floor.0, StatusCode::UNPROCESSABLE_ENTITY);
    let change = with_floor(no_floor);
    let upgrade = server.sync(&change, false).await;
    assert_eq!(upgrade.0, StatusCode::CONFLICT);
    assert_eq!(
        upgrade.1["error"]["code"],
        "INSTRUCTION_MODULES_UPGRADE_REQUIRED"
    );
    assert_eq!(global(&server.snapshot(false).await.1), &legacy);

    let mut ambiguous = value.clone();
    ambiguous["text"] = json!("Another authority");
    let invalid = with_floor(server.request(vec![template(stale_base, ambiguous)]));
    assert_eq!(
        server.sync(&invalid, true).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let incorrect_scope = with_floor(server.request(vec![json!({
        "kind":"template","id":server.personal.id,"base_revision":0,"value":value,
    })]));
    assert_eq!(
        server.sync(&incorrect_scope, true).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        server.snapshot(false).await.1["requires_instruction_modules"],
        false
    );

    let response = server.sync(&change, true).await;
    assert_eq!(response.0, StatusCode::OK);
    assert_eq!(global(&response.1), &value);
    assert_eq!(response.1["requires_instruction_modules"], true);
    assert_eq!(server.sync(&change, false).await.0, StatusCode::CONFLICT);
    assert_eq!(server.sync(&change, true).await, response);
    let legacy_get = server.snapshot(false).await;
    assert_eq!(legacy_get.0, StatusCode::CONFLICT);
    assert_eq!(
        legacy_get.1["error"]["code"],
        "INSTRUCTION_MODULES_UPGRADE_REQUIRED"
    );

    let stale_writer = server.request(vec![template(
        stale_base,
        json!({"text":"Old client write"}),
    )]);
    assert_eq!(
        server.sync(&stale_writer, false).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(server.sync(&legacy_request, true).await, legacy_ack);
    assert_eq!(server.sync(&legacy_request, false).await, legacy_ack);

    let recovered = server.snapshot(true).await;
    assert_eq!(recovered.0, StatusCode::OK);
    assert_eq!(recovered.1["capabilities"]["instruction_modules_v1"], true);
    assert_eq!(recovered.1["requires_instruction_modules"], true);
    assert_eq!(global(&recovered.1), &value);

    let mut downgrade = server.request(vec![template(server.template_revision(), legacy)]);
    downgrade["requires_instruction_modules"] = json!(false);
    let refused = server.sync(&downgrade, true).await;
    assert_eq!(refused.0, StatusCode::OK);
    assert_eq!(refused.1["applied"], json!([]));
    assert_eq!(refused.1["conflicts"][0]["kind"], "template");
    assert_eq!(global(&refused.1), &value);

    let cleared =
        with_floor(server.request(vec![template(server.template_revision(), Value::Null)]));
    let deletion = server.sync(&cleared, true).await;
    assert_eq!(deletion.0, StatusCode::OK);
    assert_eq!(global(&deletion.1), &Value::Null);
    assert_eq!(deletion.1["requires_instruction_modules"], true);
    let reopened = State::open(server._data.path().into(), None).unwrap();
    let snapshot = store::snapshot(&reopened.lock().unwrap()).unwrap();
    assert_eq!(snapshot["requires_instruction_modules"], true);
    assert_eq!(global(&snapshot), &Value::Null);
    assert_eq!(server.snapshot(false).await.0, StatusCode::CONFLICT);
}

#[tokio::test]
async fn empty_instruction_projection_can_activate_durable_floor() {
    let server = Server::start().await;
    let stale_cursor = with_floor(server.request(vec![server.project()]));
    let mut stale_cursor = stale_cursor;
    stale_cursor["accepted_move_seq"] = json!(1);
    let stale = server.sync(&stale_cursor, true).await;
    assert_eq!(stale.1["move_result"]["status"], "stale");
    assert_eq!(stale.1["requires_instruction_modules"], false);
    assert!(stale.1["database_id"].is_null());

    let request = with_floor(server.request(vec![server.project()]));
    let accepted = server.sync(&request, true).await;
    assert_eq!(accepted.0, StatusCode::OK);
    assert_eq!(accepted.1["records"].as_array().unwrap().len(), 1);
    assert_eq!(accepted.1["requires_instruction_modules"], true);
    assert_eq!(server.snapshot(false).await.0, StatusCode::CONFLICT);
    assert_eq!(
        server.snapshot(true).await.1["requires_instruction_modules"],
        true
    );

    let existing = Server::start().await;
    let binding = existing
        .sync(&existing.request(vec![existing.project()]), false)
        .await;
    let floor_only = existing
        .sync(&with_floor(existing.request(vec![])), true)
        .await;
    assert_eq!(floor_only.0, StatusCode::OK);
    assert_eq!(floor_only.1["revision"], binding.1["revision"]);
    assert_eq!(floor_only.1["requires_instruction_modules"], true);
}

#[tokio::test]
async fn move_seed_rolls_back_module_floor_on_refusal_and_commits_it_with_project_policy() {
    let server = Server::start().await;
    let project = pts_domain::Project::new("Another project".into());
    let modules = structured();
    let policy = json!({
        "kind":"template","id":project.id,"base_revision":0,
        "value":{"format":"modules/1","value":{
            "scope":"project","mode":"inherit","protected":true,
            "own":modules["value"]["book"],
        }},
    });
    let changes = vec![
        server.project(),
        json!({
            "kind":"project","id":project.id,"base_revision":0,
            "value":{"project":project,"parent_project_id":server.personal.id},
        }),
        policy.clone(),
    ];
    let mut invalid = with_floor(server.request(changes.clone()));
    invalid["changes"][1]["value"]["parent_project_id"] = json!(Uuid::new_v4());
    invalid["move_v1"] = json!({"kind":"seed","id":Uuid::new_v4(),"retired":[]});
    let refusal = server.sync(&invalid, true).await;
    assert_eq!(refusal.0, StatusCode::OK);
    assert_eq!(refusal.1["move_result"]["status"], "conflict");
    assert_eq!(refusal.1["requires_instruction_modules"], false);
    assert_eq!(refusal.1["move_seq"], 0);
    assert!(refusal.1["database_id"].is_null());
    assert_eq!(server.sync(&invalid, true).await, refusal);
    assert_eq!(server.snapshot(false).await.0, StatusCode::OK);

    let mut seed = with_floor(server.request(changes));
    seed["move_v1"] = json!({"kind":"seed","id":Uuid::new_v4(),"retired":[]});
    let accepted = server.sync(&seed, true).await;
    assert_eq!(accepted.0, StatusCode::OK);
    assert_eq!(accepted.1["move_result"]["status"], "applied");
    assert_eq!(accepted.1["move_seq"], 1);
    assert_eq!(accepted.1["requires_instruction_modules"], true);
    let response = server.snapshot(true).await;
    assert_eq!(response.0, StatusCode::OK);
    assert_eq!(response.1["requires_instruction_modules"], true);
    let template = response.1["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "template")
        .unwrap();
    assert_eq!(template["value"], policy["value"]);
    let old = server.snapshot(false).await;
    assert_eq!(
        old.1["error"]["code"],
        "INSTRUCTION_MODULES_UPGRADE_REQUIRED"
    );
}

#[tokio::test]
async fn ordinary_conflict_receipts_commit_floor_without_applying_conflicting_rows() {
    let graph = Server::start().await;
    let bound = graph
        .sync(&graph.request(vec![graph.project()]), false)
        .await;
    let invalid_graph = with_floor(graph.request(vec![json!({
        "kind":"template","id":Uuid::new_v4(),"base_revision":0,"value":{"text":"Orphan"},
    })]));
    let refused = graph.sync(&invalid_graph, true).await;
    assert_eq!(refused.0, StatusCode::OK);
    assert_eq!(refused.1["applied"], json!([]));
    assert_eq!(refused.1["conflicts"][0]["reason"], "dependent_records");
    assert_eq!(refused.1["records"], bound.1["records"]);
    assert_eq!(refused.1["revision"], bound.1["revision"]);
    assert_eq!(refused.1["requires_instruction_modules"], true);
    assert_eq!(graph.sync(&invalid_graph, true).await, refused);
    assert_eq!(graph.snapshot(false).await.0, StatusCode::CONFLICT);

    let moved = Server::start().await;
    let id = Uuid::new_v4();
    let address = format!("{}/{}", moved.personal.id, id);
    let mut seed = moved.request(vec![moved.project()]);
    seed["move_v1"] =
        json!({"kind":"seed","id":Uuid::new_v4(),"retired":[format!("task:{address}")]});
    let seeded = moved.sync(&seed, false).await;
    assert_eq!(seeded.1["requires_instruction_modules"], false);
    let tombstone = seeded.1["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == address)
        .unwrap();
    let mut retired = with_floor(moved.request(vec![json!({
        "kind":"task", "id":address, "base_revision":tombstone["revision"], "value":null,
    })]));
    retired["accepted_move_seq"] = json!(1);
    let refused = moved.sync(&retired, true).await;
    assert_eq!(refused.0, StatusCode::OK);
    assert_eq!(refused.1["applied"], json!([]));
    assert_eq!(refused.1["conflicts"][0]["reason"], "retired_task_address");
    assert_eq!(refused.1["records"], seeded.1["records"]);
    assert_eq!(refused.1["requires_instruction_modules"], true);
    assert_eq!(moved.sync(&retired, true).await, refused);
    assert_eq!(moved.snapshot(false).await.0, StatusCode::CONFLICT);
}
