use pts_sync_server::{Shared, State, api, store};
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

const FIRST: &str = "2026-01-03";
const NEXT: &str = "2026-01-04";
const CREATED: &str = "2026-01-01T12:00:00Z";
const SERIES: &str = "9a400000-0000-4000-8000-000000000001";
const OCCURRENCE_A: &str = "9a400000-0000-4000-8000-000000000002";
const OCCURRENCE_B: &str = "9a400000-0000-4000-8000-000000000003";
const OCCURRENCE_KEY: &str = "pts.recurrence_occurrence";
const EQUIVALENT_FIRST: &str = "+2026-1-03";
const EQUIVALENT_NEXT: &str = "+2026-1-04";

struct Fixture {
    _data: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
    state: Shared,
    client: Client,
    base: String,
    keys: [String; 3],
    database: Uuid,
    project: Uuid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let state = State::open(data.path().into(), None).unwrap();
        let keys = ["desktop A", "desktop B", "fresh desktop"].map(|name| {
            store::issue_key(&state.lock().unwrap(), name, "desktop")
                .unwrap()
                .1
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server_state = state.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, api::router(server_state))
                .await
                .unwrap()
        });
        let fixture = Self {
            _data: data,
            server,
            state,
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap(),
            base,
            keys,
            database: Uuid::new_v4(),
            project: Uuid::new_v4(),
        };
        let seeded = fixture
            .push(
                0,
                vec![
                    change(
                        "project",
                        fixture.project.to_string(),
                        0,
                        json!({
                            "project": {
                                "schema_version": 1, "id": fixture.project, "name": "Synthetic",
                                "description": "", "created_at": CREATED, "updated_at": CREATED,
                                "archived_at": null, "revision": 1
                            },
                            "parent_project_id": null
                        }),
                    ),
                    fixture.task_change(SERIES, 0, fixture.series()),
                ],
            )
            .await;
        assert_eq!(seeded["applied"].as_array().unwrap().len(), 2);
        fixture
    }

    fn task(&self, id: &str) -> Value {
        json!({
            "schema_version": 2, "id": id, "project_id": self.project, "parent_task_id": null,
            "title": "Synthetic series", "description": "", "status": "todo", "priority": "none",
            "planned_on": FIRST, "due": null, "tags": [], "checklist": [], "file_links": [],
            "source": null, "outcome": "", "created_at": CREATED, "updated_at": CREATED,
            "completed_at": null, "deleted_at": null, "revision": 1, "extensions": {}
        })
    }

    fn series(&self) -> Value {
        let mut task = self.task(SERIES);
        task["extensions"]["pts.recurrence"] =
            json!({"kind":"interval","every_days":1,"start_on":FIRST,"timezone":"Etc/UTC"});
        task
    }

    fn task_id(&self, id: &str) -> String {
        format!("{}/{id}", self.project)
    }

    fn task_change(&self, id: &str, revision: u64, value: Value) -> Value {
        change("task", self.task_id(id), revision, value)
    }

    fn completion(&self, id: &str, revision: u64, instant: &str, outcome: &str) -> Vec<Value> {
        let mut history = self.task(id);
        history["status"] = json!("done");
        history["outcome"] = json!(outcome);
        history["created_at"] = json!(instant);
        history["updated_at"] = json!(instant);
        history["completed_at"] = json!(instant);
        history["extensions"][OCCURRENCE_KEY] = json!({"series_id":SERIES,"scheduled_on":FIRST});

        let mut next = self.series();
        next["planned_on"] = json!(NEXT);
        next["revision"] = json!(2);
        next["updated_at"] = json!(instant);
        vec![
            self.task_change(id, 0, history),
            self.task_change(SERIES, revision, next),
        ]
    }

    fn request(&self, changes: Vec<Value>) -> Value {
        let mut request = json!({
            "request_id": Uuid::new_v4(), "database_id": self.database,
            "personal_project_id": self.project, "changes": changes
        });
        if let Some(master) = request["changes"].as_array().unwrap().iter().find(|c| {
            c["id"] == self.task_id(SERIES) && !c["value"]["extensions"]["pts.recurrence"].is_null()
        }) {
            request["recurrence_bases"] = json!({ self.task_id(SERIES): master["base_revision"] });
        }
        request
    }

    async fn post(&self, device: usize, request: &Value) -> Response {
        self.client
            .post(format!("{}/v1/sync", self.base))
            .bearer_auth(&self.keys[device])
            .json(request)
            .send()
            .await
            .unwrap()
    }

    async fn post_upgraded(&self, device: usize, request: &Value) -> Response {
        self.client
            .post(format!("{}/v1/sync", self.base))
            .bearer_auth(&self.keys[device])
            .header("x-pts-recurrence-fence", "1")
            .json(request)
            .send()
            .await
            .unwrap()
    }

    async fn push(&self, device: usize, changes: Vec<Value>) -> Value {
        successful_json(self.post(device, &self.request(changes)).await).await
    }

    async fn snapshot(&self, device: usize) -> Value {
        successful_json(
            self.client
                .get(format!("{}/v1/snapshot", self.base))
                .bearer_auth(&self.keys[device])
                .send()
                .await
                .unwrap(),
        )
        .await
    }
}

fn change(kind: &str, id: String, revision: u64, value: Value) -> Value {
    json!({"kind":kind,"id":id,"base_revision":revision,"value":value})
}

async fn successful_json(response: Response) -> Value {
    let status = response.status();
    let body = response.json::<Value>().await.unwrap();
    assert!(status.is_success(), "{status} {body}");
    body
}

fn records(snapshot: &Value) -> &[Value] {
    snapshot["records"].as_array().unwrap()
}

fn record<'a>(snapshot: &'a Value, id: &str) -> &'a Value {
    records(snapshot)
        .iter()
        .find(|row| row["kind"] == "task" && row["id"] == id)
        .unwrap()
}

fn revision(record: &Value) -> u64 {
    record["revision"].as_u64().unwrap()
}

fn active_occurrences(snapshot: &Value) -> Vec<&Value> {
    records(snapshot)
        .iter()
        .filter(|row| {
            let occurrence = &row["value"]["extensions"][OCCURRENCE_KEY];
            row["kind"] == "task"
                && row["deleted"] == false
                && row["value"]["deleted_at"].is_null()
                && occurrence["series_id"] == SERIES
                && occurrence["scheduled_on"] == FIRST
        })
        .collect()
}

fn alternate_spelling(history: &mut Value) {
    let series = Uuid::parse_str(SERIES)
        .unwrap()
        .simple()
        .to_string()
        .to_uppercase();
    history["planned_on"] = json!(EQUIVALENT_FIRST);
    history["extensions"][OCCURRENCE_KEY] =
        json!({"series_id":series,"scheduled_on":EQUIVALENT_FIRST});
}

#[tokio::test]
async fn equivalent_day_and_series_id_spellings_share_one_published_run() {
    let f = Fixture::start().await;
    let id = f.task_id(SERIES);
    let base = revision(record(&f.snapshot(0).await, &id));
    let mut first = f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "First");
    alternate_spelling(&mut first[0]["value"]);
    first[1]["value"]["planned_on"] = json!(EQUIVALENT_NEXT);
    let first = f.push(0, first).await;
    assert_eq!(first["applied"].as_array().unwrap().len(), 2);
    let before = f.snapshot(2).await;
    let base = revision(record(&before, &id));
    let duplicate = f
        .push(
            1,
            f.completion(OCCURRENCE_B, base, "2026-01-03T12:30:00Z", "Duplicate"),
        )
        .await;
    assert_eq!(
        duplicate["recurrence_conflicts"][0]["reason"],
        "run_already_published"
    );
    assert_eq!(duplicate["applied"], json!([]));
    assert_eq!(f.snapshot(2).await, before);
    assert_eq!(
        record(&before, &f.task_id(OCCURRENCE_A))["value"]["planned_on"],
        EQUIVALENT_FIRST
    );
    assert!(before["recurrence_issues"].is_null());
}

#[tokio::test]
async fn stale_series_does_not_publish_history_without_advancing_plan() {
    let f = Fixture::start().await;
    let series_id = f.task_id(SERIES);
    let offline = f.snapshot(0).await;
    let base = revision(record(&offline, &series_id));
    let completion = f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "A result");

    let mut renamed = record(&f.snapshot(1).await, &series_id)["value"].clone();
    renamed["title"] = json!("Renamed on B");
    renamed["revision"] = json!(2);
    renamed["updated_at"] = json!("2026-01-03T11:00:00Z");
    let rename = f.push(1, vec![f.task_change(SERIES, base, renamed)]).await;
    assert_eq!(rename["applied"].as_array().unwrap().len(), 1);

    let result = f.push(0, completion).await;
    let snapshot = f.snapshot(2).await;
    let series = &record(&snapshot, &series_id)["value"];
    let history = active_occurrences(&snapshot);
    assert_eq!(series["title"], "Renamed on B");
    if history.is_empty() {
        let conflicts = result["conflicts"].as_array().unwrap();
        assert!(
            conflicts.iter().any(|entry| {
                entry["incoming"]["planned_on"] == NEXT
                    && entry["current"]["value"]["title"] == "Renamed on B"
            }),
            "The rejected advance lost the conflicting choices: {result}"
        );
    } else {
        assert_eq!(
            series["planned_on"], NEXT,
            "Fresh snapshot kept the due date despite publishing history: {history:?}"
        );
    }
}

#[tokio::test]
async fn same_scheduled_occurrence_survives_resolution_and_replay_only_once() {
    let f = Fixture::start().await;
    let series_id = f.task_id(SERIES);
    let base_a = revision(record(&f.snapshot(0).await, &series_id));
    let base_b = revision(record(&f.snapshot(1).await, &series_id));
    let a = f.completion(OCCURRENCE_A, base_a, "2026-01-03T12:00:00Z", "A result");
    let b = f.request(f.completion(OCCURRENCE_B, base_b, "2026-01-03T13:00:00Z", "B result"));

    let first = f.push(0, a).await;
    assert_eq!(first["applied"].as_array().unwrap().len(), 2);
    let second = successful_json(f.post(1, &b).await).await;
    assert!(
        second["conflicts"].as_array().unwrap().iter().any(|entry| {
            entry["incoming"]["updated_at"] == "2026-01-03T13:00:00Z"
                && entry["current"]["value"]["updated_at"] == "2026-01-03T12:00:00Z"
        }),
        "Second device lost the competing values: {second}"
    );

    let replay = successful_json(f.post(1, &b).await).await;
    assert_eq!(replay, second);
    let accepted_remote = f.push(1, vec![]).await;
    assert_eq!(
        record(&accepted_remote, &series_id)["value"]["planned_on"],
        NEXT
    );

    let restored = f.snapshot(2).await;
    let history = active_occurrences(&restored);
    assert_eq!(
        history.len(),
        1,
        "Fresh snapshot contained duplicate history: {history:?}"
    );
    assert_eq!(history[0]["value"]["outcome"], "A result");
}

async fn assert_published_history_unchanged(rewrite: bool) {
    let f = Fixture::start().await;
    let base = revision(record(&f.snapshot(0).await, &f.task_id(SERIES)));
    let completion = f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "A result");
    let published = f.push(0, completion).await;
    assert_eq!(published["applied"].as_array().unwrap().len(), 2);

    let snapshot = f.snapshot(1).await;
    let id = f.task_id(OCCURRENCE_A);
    let original = record(&snapshot, &id);
    let value = if rewrite {
        let mut edited = original["value"].clone();
        edited["title"] = json!("Legacy edit");
        edited["revision"] = json!(2);
        edited["updated_at"] = json!("2026-01-03T13:00:00Z");
        edited
    } else {
        Value::Null
    };
    let request = f.request(vec![f.task_change(OCCURRENCE_A, revision(original), value)]);
    let response = f.post(1, &request).await;
    let status = response.status();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "RECURRENCE_UPGRADE_REQUIRED"
    );
    let restored = f.snapshot(2).await;
    let actual = records(&restored).iter().find(|row| row["id"] == id);
    assert_eq!(
        actual.map(|row| &row["value"]),
        Some(&original["value"]),
        "Legacy request changed published history: {actual:?}"
    );
}

#[tokio::test]
async fn matching_revision_legacy_patch_cannot_rewrite_published_history() {
    assert_published_history_unchanged(true).await;
}

#[tokio::test]
async fn matching_revision_legacy_tombstone_cannot_delete_published_history() {
    assert_published_history_unchanged(false).await;
}

#[tokio::test]
async fn legacy_pending_replays_old_receipt_but_unapplied_request_cannot_publish_half() {
    let f = Fixture::start().await;
    let before = f.snapshot(0).await;
    let id = f.task_id(SERIES);
    let base = revision(record(&before, &id));
    let mut legacy = f.request(f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "Legacy"));
    legacy.as_object_mut().unwrap().remove("recurrence_bases");
    let unsupported = f.post(1, &legacy).await;
    assert_eq!(unsupported.status(), StatusCode::CONFLICT);
    assert_eq!(
        unsupported.json::<Value>().await.unwrap()["error"]["code"],
        "RECURRENCE_UPGRADE_REQUIRED"
    );
    assert_eq!(f.snapshot(2).await, before);
    let refused = successful_json(f.post_upgraded(1, &legacy).await).await;
    assert_eq!(
        refused["recurrence_conflicts"][0]["reason"],
        "recurrence_upgrade_required"
    );
    assert_eq!(f.snapshot(2).await, before);

    let mut old_receipt = {
        let conn = f.state.lock().unwrap();
        for change in legacy["changes"].as_array().unwrap() {
            store::put(
                &conn,
                "task",
                change["id"].as_str().unwrap(),
                &change["value"],
            )
            .unwrap();
        }
        store::snapshot(&conn).unwrap()
    };
    old_receipt.as_object_mut().unwrap().remove("capabilities");
    old_receipt["applied"] = json!([]);
    old_receipt["conflicts"] = json!([]);
    {
        let conn = f.state.lock().unwrap();
        let (device, _) = store::authenticate(&conn, &f.keys[0]).unwrap();
        let request_id = serde_json::from_value(legacy["request_id"].clone()).unwrap();
        store::save_receipt(&conn, &device, "sync", &request_id, &legacy, &old_receipt).unwrap();
    }
    let replayed = successful_json(f.post(0, &legacy).await).await;
    assert_eq!(replayed, old_receipt);
    assert_eq!(
        successful_json(f.post_upgraded(0, &legacy).await).await,
        old_receipt
    );
    assert_eq!(active_occurrences(&f.snapshot(2).await).len(), 1);
}

#[tokio::test]
async fn old_duplicate_history_is_visible_and_blocks_only_its_family() {
    let f = Fixture::start().await;
    let id = f.task_id(SERIES);
    let base = revision(record(&f.snapshot(0).await, &id));
    f.push(
        0,
        f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "A result"),
    )
    .await;
    {
        let conn = f.state.lock().unwrap();
        let mut duplicate = f.completion(
            OCCURRENCE_B,
            base,
            "2026-01-03T13:00:00Z",
            "Legacy duplicate",
        );
        alternate_spelling(&mut duplicate[0]["value"]);
        store::put(
            &conn,
            "task",
            &f.task_id(OCCURRENCE_B),
            &duplicate[0]["value"],
        )
        .unwrap();
    }
    let snapshot = f.snapshot(2).await;
    assert_eq!(
        record(&snapshot, &f.task_id(OCCURRENCE_B))["value"]["planned_on"],
        EQUIVALENT_FIRST
    );
    assert_eq!(
        snapshot["recurrence_issues"],
        json!([{"id":id,"reason":"duplicate_published_run"}])
    );
    let master = record(&snapshot, &id);
    let mut renamed = master["value"].clone();
    renamed["title"] = json!("Blocked rename");
    let result = f
        .push(
            0,
            vec![
                f.task_change(SERIES, revision(master), renamed),
                change("template", "global".into(), 0, json!({"text":"Unrelated"})),
            ],
        )
        .await;
    assert_eq!(
        result["recurrence_conflicts"][0]["reason"],
        "duplicate_published_run"
    );
    assert_eq!(result["applied"].as_array().unwrap().len(), 1);
    assert_eq!(result["applied"][0]["kind"], "template");
    let after = f.snapshot(2).await;
    assert_eq!(
        record(&after, &f.task_id(OCCURRENCE_A))["value"]["outcome"],
        "A result"
    );
    assert_eq!(
        record(&after, &f.task_id(OCCURRENCE_B))["value"]["outcome"],
        "Legacy duplicate"
    );
}

#[tokio::test]
async fn disabling_and_soft_deleting_master_retains_history_and_its_fence() {
    let f = Fixture::start().await;
    let id = f.task_id(SERIES);
    let base = revision(record(&f.snapshot(0).await, &id));
    let published = f
        .push(
            0,
            f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "Preserved"),
        )
        .await;
    let master = record(&published, &id);
    let mut disabled = master["value"].clone();
    disabled["extensions"]
        .as_object_mut()
        .unwrap()
        .remove("pts.recurrence");
    disabled["deleted_at"] = json!("2026-01-03T14:00:00Z");
    let mut update = f.request(vec![f.task_change(SERIES, revision(master), disabled)]);
    update["recurrence_bases"] = json!({ (id): published["revision"] });
    let updated = successful_json(f.post(0, &update).await).await;
    assert_eq!(updated["applied"].as_array().unwrap().len(), 1);
    assert!(updated["recurrence_issues"].is_null());
    assert_eq!(
        active_occurrences(&updated)[0]["value"]["outcome"],
        "Preserved"
    );
    let history = record(&updated, &f.task_id(OCCURRENCE_A));
    let mut stripped = history["value"].clone();
    stripped["extensions"]
        .as_object_mut()
        .unwrap()
        .remove(OCCURRENCE_KEY);
    let stripped = f.request(vec![f.task_change(
        OCCURRENCE_A,
        revision(history),
        stripped,
    )]);
    let result = successful_json(f.post_upgraded(0, &stripped).await).await;
    assert_eq!(
        result["recurrence_conflicts"][0]["reason"],
        "immutable_published_run"
    );
    assert_eq!(
        active_occurrences(&result)[0]["value"]["outcome"],
        "Preserved"
    );
}

#[tokio::test]
async fn hard_tombstone_cannot_remove_master_with_published_history() {
    let f = Fixture::start().await;
    let id = f.task_id(SERIES);
    let base = revision(record(&f.snapshot(0).await, &id));
    let published = f
        .push(
            0,
            f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "Preserved"),
        )
        .await;
    let before = f.snapshot(2).await;
    let mut request = f.request(vec![f.task_change(
        SERIES,
        revision(record(&before, &id)),
        Value::Null,
    )]);
    request["recurrence_bases"] = json!({ (id): published["revision"] });
    let refused = successful_json(f.post(1, &request).await).await;
    assert_eq!(
        refused["recurrence_conflicts"][0]["reason"],
        "published_history_requires_series"
    );
    assert_eq!(refused["applied"], json!([]));
    assert_eq!(f.snapshot(2).await, before);
}

#[tokio::test]
async fn legacy_master_tombstone_is_reported_without_removing_published_history() {
    let f = Fixture::start().await;
    let id = f.task_id(SERIES);
    let base = revision(record(&f.snapshot(0).await, &id));
    f.push(
        0,
        f.completion(OCCURRENCE_A, base, "2026-01-03T12:00:00Z", "Preserved"),
    )
    .await;
    let deletion = {
        let conn = f.state.lock().unwrap();
        store::put(&conn, "task", &id, &Value::Null).unwrap()
    };
    let snapshot = f.snapshot(2).await;
    assert_eq!(record(&snapshot, &id)["deleted"], true);
    assert_eq!(
        snapshot["recurrence_issues"],
        json!([{"id":id,"reason":"missing_series"}])
    );
    assert_eq!(
        active_occurrences(&snapshot)[0]["value"]["outcome"],
        "Preserved"
    );
    let mut repair = f.series();
    repair["planned_on"] = json!(NEXT);
    let refused = f
        .push(1, vec![f.task_change(SERIES, deletion, repair)])
        .await;
    assert_eq!(
        refused["recurrence_conflicts"][0]["reason"],
        "missing_series"
    );
    assert_eq!(f.snapshot(2).await, snapshot);
}
