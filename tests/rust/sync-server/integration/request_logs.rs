//! Real process/request logging checks with isolated storage and local model stubs.
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use pts_sync_server::{State, hash, store};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    net::TcpListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

const PRIVATE: &str = "PRIVATE_RECORDING_PAYLOAD";
const PREFIX: &str = "/PRIVATE_RECORDING_PAYLOAD_URL";

struct Process(Child);
impl Process {
    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}
struct Harness {
    _directory: tempfile::TempDir,
    process: Process,
    log: PathBuf,
    base: String,
    key: String,
    client: reqwest::Client,
}
impl Harness {
    async fn start(asr: Option<&str>, llm: Option<&str>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("data");
        let state = State::open(root.clone(), None).unwrap();
        let (_, key) =
            store::issue_key(&state.lock().unwrap(), "isolated log test", "mobile").unwrap();
        let project_id = Uuid::from_u128(42).to_string();
        let project = json!({"schema_version":1,"id":project_id,"name":"fixture","created_at":pts_sync_server::now(),"updated_at":pts_sync_server::now(),"archived_at":null,"deleted_at":null,"revision":1});
        store::put(&state.lock().unwrap(), "project", &project_id, &project).unwrap();
        drop(state);
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let address = format!("127.0.0.1:{port}");
        let log = directory.path().join("stderr.jsonl");
        let mut command = Command::new(env!("CARGO_BIN_EXE_pts-sync-server"));
        command
            .env_clear()
            .arg("serve")
            .env("PTS_SERVER_DATA", root)
            .env("PTS_SERVER_BIND", &address)
            .env("PTS_PROCESSING_ALLOW_HTTP", "true")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(File::create(&log).unwrap());
        if let Some(url) = asr {
            command
                .env("PTS_ASR_URL", url)
                .env("PTS_ASR_KEY", "PRIVATE_RECORDING_PAYLOAD_ASR_KEY");
        }
        if let Some(url) = llm {
            command
                .env("PTS_PROCESSOR_URL", url)
                .env("PTS_PROCESSOR_KEY", "PRIVATE_RECORDING_PAYLOAD_LLM_KEY");
        }
        let mut harness = Self {
            _directory: directory,
            process: Process(command.spawn().unwrap()),
            log,
            base: format!("http://{address}"),
            key,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                harness.process.0.try_wait().unwrap().is_none(),
                "Isolated sync process exited during startup"
            );
            if let Ok(response) = harness
                .client
                .get(format!("{}/health", harness.base))
                .send()
                .await
            {
                assert_eq!(response.status(), 200);
                break;
            }
            assert!(Instant::now() < deadline, "Isolated sync startup timed out");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        harness
    }
    async fn upload(&self) -> Uuid {
        let id = Uuid::new_v4();
        let response = self
            .client
            .put(format!(
                "{}/v1/recordings/{id}?kind=task&project_id=00000000-0000-0000-0000-00000000002a",
                self.base
            ))
            .bearer_auth(&self.key)
            .header("Content-Type", "audio/mpeg")
            .header("X-Audio-SHA256", hash(PRIVATE.as_bytes()))
            .header("X-Created-At", "2026-12-11T00:00:00Z")
            .body(PRIVATE.to_owned())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        id
    }
    async fn wait_state(&self, id: Uuid, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let response: Value = self
                .client
                .get(format!("{}/v1/recordings/{id}", self.base))
                .bearer_auth(&self.key)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if response["recording"]["state"] == expected {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "Recording did not reach expected state"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    async fn wait_finished_model_request(&self) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if self
                .events()
                .iter()
                .any(|e| e["event"] == "model_request_finished")
            {
                return;
            }
            assert!(Instant::now() < deadline, "No model request completion log");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    fn events(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }
    fn assert_private(&self) {
        let logs = fs::read_to_string(&self.log).unwrap();
        assert!(
            !logs.contains(PRIVATE),
            "Request logs disclosed private request/response data"
        );
        assert!(
            !logs.contains(&self.key),
            "Request logs disclosed a device key"
        );
        assert!(
            !logs.contains(&self.base),
            "Request logs disclosed an original endpoint URL"
        );
    }
}

fn assert_pairs(events: &[Value], prefix: &str) -> Vec<Value> {
    let started_name = format!("{prefix}_started");
    let finished_name = format!("{prefix}_finished");
    let mut starts = Vec::new();
    let mut finished = Vec::new();
    for event in events {
        assert_eq!(event["service"], "sync");
        assert!(
            event["message"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        assert!(
            !event
                .as_object()
                .unwrap()
                .keys()
                .any(|key| key.ends_with("request_id"))
        );
        let timestamp = event["timestamp"].as_str().unwrap();
        assert!(timestamp.ends_with('Z'));
        chrono::DateTime::parse_from_rfc3339(timestamp).unwrap();
        if event["event"] == started_name {
            starts.push(event);
        }
        if event["event"] == finished_name {
            let position = starts
                .iter()
                .position(|start| {
                    ["route", "method", "recording_id", "stage", "attempt"]
                        .iter()
                        .all(|field| start[*field] == event[*field])
                })
                .expect("Completion has no matching start event");
            starts.remove(position);
            assert!(event["duration_ms"].is_u64());
            assert_eq!(
                event["level"],
                match event["outcome"].as_str().unwrap() {
                    "success" => "info",
                    "cancelled" => "warning",
                    _ => "error",
                }
            );
            finished.push(event.clone());
        }
    }
    assert!(!finished.is_empty());
    finished
}

#[tokio::test]
async fn request_logs_cover_incoming_success_auth_validation_and_unmatched_routes_privately() {
    let mut h = Harness::start(None, None).await;
    for (method, path, expected) in [
        (
            reqwest::Method::GET,
            "/health?PRIVATE_RECORDING_PAYLOAD_QUERY=secret",
            200,
        ),
        (reqwest::Method::GET, "/v1/projects", 401),
        (
            reqwest::Method::GET,
            "/PRIVATE_RECORDING_PAYLOAD_PATH?secret=query",
            401,
        ),
        (reqwest::Method::POST, "/health", 405),
    ] {
        let request = h
            .client
            .request(method, format!("{}{path}", h.base))
            .header("X-Private-Test", PRIVATE)
            .body(PRIVATE.to_owned());
        let response = request.bearer_auth(PRIVATE).send().await.unwrap();
        assert_eq!(response.status().as_u16(), expected);
    }
    let response = h
        .client
        .get(format!("{}/v1/recordings/{}", h.base, Uuid::new_v4()))
        .bearer_auth(&h.key)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    let response = h
        .client
        .put(format!(
            "{}/v1/recordings/{}?kind=invalid",
            h.base,
            Uuid::new_v4()
        ))
        .bearer_auth(&h.key)
        .body(PRIVATE.to_owned())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 422);
    let recording_id = Uuid::new_v4();
    let response = h
        .client
        .post(format!("{}/v1/recordings/{recording_id}/reprocess", h.base))
        .bearer_auth(&h.key)
        .json(&json!({"request_id":Uuid::new_v4()}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    h.process.stop();
    let finished = assert_pairs(&h.events(), "http_request");
    assert!(
        finished
            .iter()
            .any(|e| e["route"] == "/v1/recordings/{id}/reprocess"
                && e["recording_id"] == recording_id.to_string()
                && e["status"] == 403)
    );
    for status in [200, 401, 404, 405, 422] {
        let event = finished
            .iter()
            .find(|e| e["status"] == status)
            .expect("Missing incoming status log");
        assert_eq!(event["direction"], "incoming");
        assert_eq!(
            event["outcome"],
            if status < 400 { "success" } else { "error" }
        );
    }
    assert!(
        finished
            .iter()
            .any(|e| e["status"] == 401 && e["route"] == "unmatched")
    );
    assert!(
        finished
            .iter()
            .any(|e| e["status"] == 404 && e["route"] == "/v1/recordings/{id}")
    );
    assert!(
        finished
            .iter()
            .any(|e| e["status"] == 422 && e["route"] == "/v1/recordings/{id}")
    );
    h.assert_private();
}

#[derive(Clone, Copy)]
enum Reply {
    Success,
    Unauthorized,
    Unavailable,
    InvalidJson,
}

type AsrHeaders = Arc<Mutex<Vec<HeaderMap>>>;

async fn stub(reply: Reply) -> (String, tokio::task::JoinHandle<()>, AsrHeaders) {
    let received = AsrHeaders::default();
    let captured = received.clone();
    let app = Router::new()
        .route(
            &format!("{PREFIX}/v1/transcribe"),
            post(move |headers: HeaderMap| {
                captured.lock().unwrap().push(headers);
                async move {
                match reply {
                    Reply::Success => {
                        Json(json!({"text":"PRIVATE_RECORDING_PAYLOAD_TRANSCRIPT"})).into_response()
                    }
                    Reply::Unauthorized => (StatusCode::UNAUTHORIZED, PRIVATE).into_response(),
                    Reply::Unavailable => {
                        (StatusCode::SERVICE_UNAVAILABLE, PRIVATE).into_response()
                    }
                    Reply::InvalidJson => (StatusCode::OK, PRIVATE).into_response(),
                }
                }
            }),
        )
        .route(
            &format!("{PREFIX}/v2/process"),
            post(|| async { Json(json!({"mode":"task","title":"PRIVATE_RECORDING_PAYLOAD_TITLE","description":"PRIVATE_RECORDING_PAYLOAD_PROCESSED","model":"fixture","prompt_version":"test","mock":false})) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}{PREFIX}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, server, received)
}

#[tokio::test]
async fn request_logs_pair_successful_whisper_and_llm_requests_without_payloads() {
    let (url, stub, asr_headers) = stub(Reply::Success).await;
    let mut h = Harness::start(Some(&url), Some(&url)).await;
    let id = h.upload().await;
    h.wait_state(id, "ready").await;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !h
        .events()
        .iter()
        .any(|e| e["event"] == "recording_published")
    {
        assert!(
            Instant::now() < deadline,
            "Missing committed publication log"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.process.stop();
    let finished = assert_pairs(&h.events(), "model_request");
    assert_eq!(finished.len(), 2);
    for (stage, service, route) in [
        ("asr", "whisper", "/v1/transcribe"),
        ("llm", "processor", "/v2/process"),
    ] {
        let event = finished.iter().find(|e| e["stage"] == stage).unwrap();
        assert_eq!(event["target_service"], service);
        assert_eq!(event["direction"], "outgoing");
        assert_eq!(event["method"], "POST");
        assert_eq!(event["route"], route);
        assert_eq!(event["recording_id"], id.to_string());
        assert_eq!(event["attempt"], 1);
        assert_eq!(event["status"], 200);
        assert_eq!(event["outcome"], "success");
        assert!(event["error_code"].is_null());
    }
    let headers = asr_headers.lock().unwrap();
    assert_eq!(headers.len(), 1);
    let request_id = headers[0]["x-request-id"].to_str().unwrap();
    Uuid::parse_str(request_id).unwrap();
    assert!(!fs::read_to_string(&h.log).unwrap().contains(request_id));
    assert_eq!(
        headers[0]["x-recording-id"].to_str().unwrap(),
        id.to_string()
    );
    let events = h.events();
    let published = events
        .iter()
        .find(|e| e["event"] == "recording_published")
        .unwrap();
    assert_eq!(published["recording_id"], id.to_string());
    assert_eq!(published["outcome"], "success");
    Uuid::parse_str(published["task_id"].as_str().unwrap()).unwrap();
    h.assert_private();
    stub.abort();
}

#[tokio::test]
async fn request_logs_distinguish_http_transport_and_invalid_response_failures_privately() {
    for (reply, status, code, kind) in [
        (Some(Reply::Unauthorized), Some(401), "MODEL_ERROR", "http"),
        (Some(Reply::Unavailable), Some(503), "MODEL_ERROR", "http"),
        (
            Some(Reply::InvalidJson),
            Some(200),
            "INVALID_DATA",
            "invalid_response",
        ),
        (None, None, "ASR_UNAVAILABLE", "connect"),
    ] {
        let (url, model) = if let Some(reply) = reply {
            let (url, server, _) = stub(reply).await;
            (url, Some(server))
        } else {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}{PREFIX}", listener.local_addr().unwrap());
            drop(listener);
            (url, None)
        };
        let mut h = Harness::start(Some(&url), None).await;
        let id = h.upload().await;
        h.wait_finished_model_request().await;
        h.process.stop();
        let finished = assert_pairs(&h.events(), "model_request");
        assert_eq!(finished.len(), 1);
        let event = &finished[0];
        assert_eq!(event["recording_id"], id.to_string());
        assert_eq!(event["status"], json!(status));
        assert_eq!(event["outcome"], "error");
        assert_eq!(event["error_code"], code);
        assert_eq!(event["failure_kind"], kind);
        assert_eq!(event["attempt"], 1);
        h.assert_private();
        if let Some(model) = model {
            model.abort();
        }
    }
}
