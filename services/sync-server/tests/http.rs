use axum::{Json, Router, http::StatusCode, routing::post};
use pts_sync_server::{Models, Shared, State, api, hash, now, store, worker};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use uuid::Uuid;

struct Harness {
    _dir: tempfile::TempDir,
    state: Shared,
    base: String,
    key: String,
    device: String,
    mobile: String,
    project: Uuid,
    database: Uuid,
    personal: Uuid,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort()
    }
}
async fn harness(models: Option<Models>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), models).unwrap();
    let (device, key) = store::issue_key(&state.lock().unwrap(), "desktop", "desktop").unwrap();
    let (_, mobile) = store::issue_key(&state.lock().unwrap(), "phone", "mobile").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let cloned = state.clone();
    let server =
        tokio::spawn(async move { axum::serve(listener, api::router(cloned)).await.unwrap() });
    let personal = pts_domain::Project::new("Личное".into());
    let project = pts_domain::Project::new("Project".into());
    let database = Uuid::new_v4();
    let request = store::SyncRequest {
        request_id: Uuid::new_v4(),
        database_id: database,
        personal_project_id: personal.id,
        changes: vec![
            store::Change {
                kind: "project".into(),
                id: personal.id.to_string(),
                base_revision: 0,
                value: json!({"project":personal,"parent_project_id":null}),
            },
            store::Change {
                kind: "project".into(),
                id: project.id.to_string(),
                base_revision: 0,
                value: json!({"project":project,"parent_project_id":null}),
            },
        ],
    };
    store::sync(&mut state.lock().unwrap(), &device, request).unwrap();
    Harness {
        _dir: dir,
        state,
        base,
        key,
        device,
        mobile,
        project: project.id,
        database,
        personal: personal.id,
        server,
    }
}
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap()
}
async fn upload(h: &Harness, id: Uuid, kind: &str, audio: &[u8]) -> reqwest::Response {
    upload_category(h, id, kind, audio, None).await
}
async fn upload_category(
    h: &Harness,
    id: Uuid,
    kind: &str,
    audio: &[u8],
    category: Option<&str>,
) -> reqwest::Response {
    let mut url = if kind == "task" {
        format!(
            "{}/v1/recordings/{id}?kind=task&project_id={}",
            h.base, h.project
        )
    } else {
        format!("{}/v1/recordings/{id}?kind=diary", h.base)
    };
    if let Some(category) = category {
        url.push_str(&format!("&category={category}"));
    }
    client()
        .put(url)
        .bearer_auth(&h.mobile)
        .header("Content-Type", "audio/mpeg")
        .header("X-Audio-SHA256", hash(audio))
        .header("X-Created-At", "2026-12-10T00:00:00Z")
        .body(audio.to_vec())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn access_revocation_json_and_snapshot_cas() {
    let h = harness(None).await;
    let c = client();
    assert_eq!(
        c.get(format!("{}/v1/info", h.base))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        c.get(format!("{}/v1/snapshot", h.base))
            .bearer_auth(&h.mobile)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let oversized = c
        .post(format!("{}/v1/sync", h.base))
        .bearer_auth(&h.key)
        .header("Content-Type", "application/json")
        .body(vec![b' '; pts_sync_server::SNAPSHOT_LIMIT + 1])
        .send()
        .await
        .unwrap();
    assert_eq!(oversized.status(), 413);
    assert_eq!(
        oversized.json::<Value>().await.unwrap()["error"]["code"],
        "LIMIT_EXCEEDED"
    );
    let bad = c
        .post(format!("{}/v1/sync", h.base))
        .bearer_auth(&h.key)
        .header("Content-Type", "application/json")
        .body("{bad")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 422);
    assert_eq!(
        bad.json::<Value>().await.unwrap()["error"]["code"],
        "INVALID_DATA"
    );
    let id = Uuid::new_v4();
    let request = json!({"request_id":id,"database_id":h.database,"personal_project_id":h.personal,"changes":[{"kind":"template","id":"global","base_revision":0,"value":{"text":"first"}}]});
    let first: Value = c
        .post(format!("{}/v1/sync", h.base))
        .bearer_auth(&h.key)
        .json(&request)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let repeat: Value = c
        .post(format!("{}/v1/sync", h.base))
        .bearer_auth(&h.key)
        .json(&request)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first, repeat);
    let mut different = request.clone();
    different["changes"][0]["value"]["text"] = json!("bad replay");
    assert_eq!(
        c.post(format!("{}/v1/sync", h.base))
            .bearer_auth(&h.key)
            .json(&different)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    different["request_id"] = json!(Uuid::new_v4());
    let conflict: Value = c
        .post(format!("{}/v1/sync", h.base))
        .bearer_auth(&h.key)
        .json(&different)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        conflict["conflicts"][0]["current"]["value"]["text"],
        "first"
    );
    assert_eq!(
        store::record(&h.state.lock().unwrap(), "template", "global")
            .unwrap()
            .unwrap()
            .value["text"],
        "first"
    );
    h.state
        .lock()
        .unwrap()
        .execute("UPDATE devices SET revoked=1 WHERE id=?1", [&h.device])
        .unwrap();
    assert_eq!(
        c.get(format!("{}/v1/snapshot", h.base))
            .bearer_auth(&h.key)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
}
#[tokio::test]
async fn audio_ack_is_idempotent_and_validates_body() {
    let h = harness(None).await;
    let id = Uuid::new_v4();
    let audio = b"test fixture bytes; ASR validity is a later stage";
    assert_eq!(upload(&h, id, "task", audio).await.status(), 201);
    assert_eq!(upload(&h, id, "task", audio).await.status(), 200);
    assert_eq!(upload(&h, id, "task", b"different").await.status(), 409);
    assert_eq!(
        store::safe_read(&h.state.root.join("audio").join(format!("{id}.mp3")), 1000).unwrap(),
        audio
    );
    let response = client()
        .put(format!(
            "{}/v1/recordings/{}?kind=task&project_id={}",
            h.base,
            Uuid::new_v4(),
            Uuid::new_v4()
        ))
        .bearer_auth(&h.mobile)
        .header("Content-Type", "audio/mpeg")
        .header("X-Audio-SHA256", hash(audio))
        .header("X-Created-At", now())
        .body(audio.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 422);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "PROJECT_UNAVAILABLE"
    );
    let id2 = Uuid::new_v4();
    let response = client()
        .put(format!("{}/v1/recordings/{id2}?kind=diary", h.base))
        .bearer_auth(&h.mobile)
        .header("Content-Type", "audio/mpeg")
        .header("X-Audio-SHA256", hash(b"not actual"))
        .header("X-Created-At", now())
        .body(audio.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 422);
    assert!(
        store::recording(&h.state.lock().unwrap(), &id2.to_string())
            .unwrap()
            .is_none()
    );
}
#[tokio::test]
async fn task_categories_validate_and_are_immutable_upload_metadata() {
    let h = harness(None).await;
    let info: Value = client()
        .get(format!("{}/v1/info", h.base))
        .bearer_auth(&h.mobile)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        info["capabilities"]["recording_task_categories"],
        json!(["active", "inactive", "idea"])
    );
    for category in ["active", "inactive", "idea"] {
        let id = Uuid::new_v4();
        let response = upload_category(&h, id, "task", b"fixture", Some(category)).await;
        assert_eq!(response.status(), 201);
        assert_eq!(
            response.json::<Value>().await.unwrap()["recording"]["category"],
            category
        );
        assert_eq!(
            upload_category(&h, id, "task", b"fixture", Some(category))
                .await
                .status(),
            200
        );
        let other = if category == "active" {
            "idea"
        } else {
            "active"
        };
        assert_eq!(
            upload_category(&h, id, "task", b"fixture", Some(other))
                .await
                .status(),
            409
        );
        assert_eq!(
            upload_category(&h, id, "task", b"replacement", Some(other))
                .await
                .status(),
            409
        );
        assert_eq!(
            store::safe_read(&h.state.root.join("audio").join(format!("{id}.mp3")), 1000).unwrap(),
            b"fixture"
        );
        assert_eq!(
            store::recording(&h.state.lock().unwrap(), &id.to_string())
                .unwrap()
                .unwrap()["category"],
            category
        );
    }
    let id = Uuid::new_v4();
    let response = upload(&h, id, "task", b"old app").await;
    assert_eq!(
        response.json::<Value>().await.unwrap()["recording"]["category"],
        "active"
    );
    assert_eq!(
        upload_category(&h, id, "task", b"old app", Some("active"))
            .await
            .status(),
        200
    );
    for category in ["", "todo", "ACTIVE", "null"] {
        assert_eq!(
            upload_category(&h, Uuid::new_v4(), "task", b"fixture", Some(category))
                .await
                .status(),
            422
        );
    }
    for category in ["active", "inactive", "idea", ""] {
        assert_eq!(
            upload_category(&h, Uuid::new_v4(), "diary", b"fixture", Some(category))
                .await
                .status(),
            422
        );
    }
    let response = upload(&h, Uuid::new_v4(), "diary", b"fixture").await;
    assert!(response.json::<Value>().await.unwrap()["recording"]["category"].is_null());
}

#[tokio::test]
async fn publication_uses_task_categories_and_replays_preserve_user_category() {
    let (url, server) = models(Arc::new(AtomicUsize::new(0))).await;
    let h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "fixture".into(),
        processor_url: url,
        processor_key: "fixture".into(),
        ..Models::default()
    }))
    .await;
    for category in ["active", "inactive", "idea"] {
        let id = Uuid::new_v4();
        assert_eq!(
            upload_category(&h, id, "task", b"fixture", Some(category))
                .await
                .status(),
            201
        );
        for _ in 0..8 {
            worker::run_once(h.state.clone()).await.unwrap();
        }
        let db = h.state.lock().unwrap();
        let recording = store::recording(&db, &id.to_string()).unwrap().unwrap();
        assert_eq!(recording["state"], "ready");
        let key = format!("{}/{}", h.project, recording["task_id"].as_str().unwrap());
        let mut task = store::record(&db, "task", &key).unwrap().unwrap().value;
        assert_eq!(
            task["extensions"]["pts.inactive"]
                .as_bool()
                .unwrap_or(false),
            category == "inactive"
        );
        assert_eq!(
            task["extensions"]["pts.idea"].as_bool().unwrap_or(false),
            category == "idea"
        );
        assert_eq!(task["extensions"]["pts.voice_recording_id"], id.to_string());
        task["extensions"]["pts.inactive"] = json!(false);
        task["extensions"]["pts.idea"] = json!(category != "idea");
        store::put(&db, "task", &key, &task).unwrap();
        db.execute(
            "UPDATE recordings SET state='transcribed',stage='llm' WHERE id=?1",
            [id.to_string()],
        )
        .unwrap();
        drop(db);
        for _ in 0..4 {
            worker::run_once(h.state.clone()).await.unwrap();
        }
        assert_eq!(
            store::record(&h.state.lock().unwrap(), "task", &key)
                .unwrap()
                .unwrap()
                .value,
            task
        );
    }
    assert_eq!(
        store::records(&h.state.lock().unwrap())
            .unwrap()
            .iter()
            .filter(|r| r.kind == "task")
            .count(),
        3
    );
    server.abort();
}

async fn models(failures: Arc<AtomicUsize>) -> (String, tokio::task::JoinHandle<()>) {
    let router=Router::new().route("/v1/transcribe",post(||async{Json(json!({"text":"Подготовить заметки для встречи.","language":"ru","model":"medium","duration_seconds":2.0}))})).route("/v2/process",post(move|Json(v):Json<Value>|{let failures=failures.clone();async move {if failures.try_update(Ordering::SeqCst,Ordering::SeqCst,|n|n.checked_sub(1)).is_ok(){return (StatusCode::SERVICE_UNAVAILABLE,Json(json!({"error":"test"})))}(StatusCode::OK,Json(json!({"mode":"task","title":"Название задачи","description":v["text"],"model":"fixture","prompt_version":"test","mock":false})))}}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, task)
}
#[tokio::test]
async fn durable_stages_task_once_and_diary_conflict() {
    let (url, model_task) = models(Arc::new(AtomicUsize::new(1))).await;
    let h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "test".into(),
        processor_url: url,
        processor_key: "test".into(),
        asr_ca_pem: None,
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    assert_eq!(upload(&h, id, "task", b"fixture").await.status(), 201);
    worker::run_once(h.state.clone()).await.unwrap();
    assert_eq!(
        store::recording(&h.state.lock().unwrap(), &id.to_string())
            .unwrap()
            .unwrap()["state"],
        "transcribed"
    );
    worker::run_once(h.state.clone()).await.unwrap();
    assert!(
        store::recording(&h.state.lock().unwrap(), &id.to_string())
            .unwrap()
            .unwrap()["transcript"]
            .as_str()
            .unwrap()
            .contains("Подготовить")
    );
    h.state
        .lock()
        .unwrap()
        .execute("UPDATE recordings SET next_attempt=0", [])
        .unwrap();
    worker::run_once(h.state.clone()).await.unwrap();
    assert_eq!(
        store::records(&h.state.lock().unwrap())
            .unwrap()
            .iter()
            .filter(|r| r.kind == "task")
            .count(),
        1
    );
    assert!(!worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(upload(&h, id, "task", b"fixture").await.status(), 200);
    let diary = Uuid::new_v4();
    upload(&h, diary, "diary", b"diary")
        .await
        .error_for_status()
        .unwrap();
    worker::run_once(h.state.clone()).await.unwrap();
    worker::run_once(h.state.clone()).await.unwrap();
    let recording = store::recording(&h.state.lock().unwrap(), &diary.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(recording["state"], "transcribed");
    assert_eq!(
        store::diary_list(&h.state.lock().unwrap()).unwrap()["files"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // Historical diary Markdown remains editable after removing the old adapter.
    {
        let mut db = h.state.lock().unwrap();
        let tx = db.transaction().unwrap();
        store::publish_diary(
            &tx,
            &h.state.root,
            &diary.to_string(),
            "transcript",
            "saved diary",
            &now(),
        )
        .unwrap();
        store::publish_diary(
            &tx,
            &h.state.root,
            &diary.to_string(),
            "processed",
            "historical diary",
            &now(),
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let list = store::diary_list(&h.state.lock().unwrap()).unwrap();
    assert_eq!(list["files"].as_array().unwrap().len(), 2);
    let fid = list["files"][0]["id"].as_str().unwrap();
    let file = store::diary_file(&h.state.lock().unwrap(), fid)
        .unwrap()
        .unwrap();
    assert!(store::file_identity(file["text"].as_str().unwrap(), fid));
    let request = json!({"request_id":Uuid::new_v4(),"base_revision":1,"name":"renamed.md","text":format!("{}\nEdited",file["text"].as_str().unwrap()),"deleted":false});
    let c = client();
    let response = c
        .put(format!("{}/v1/diary/files/{fid}", h.base))
        .bearer_auth(&h.key)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let mut stale = request.clone();
    stale["request_id"] = json!(Uuid::new_v4());
    let response = c
        .put(format!("{}/v1/diary/files/{fid}", h.base))
        .bearer_auth(&h.key)
        .json(&stale)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "FILE_CONFLICT");
    assert_eq!(body["current"]["file"]["revision"], 2);
    model_task.abort();
}
#[test]
fn safe_files_process_lock_and_cli_open_dont_reset_worker() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let id = Uuid::new_v4().to_string();
    state.lock().unwrap().execute("INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage) VALUES(?1,'diary',?2,'hash',1,'processing','llm')",rusqlite::params![id,now()]).unwrap();
    let _cli = State::open(dir.path().into(), None).unwrap();
    assert_eq!(
        store::recording(&state.lock().unwrap(), &id)
            .unwrap()
            .unwrap()["state"],
        "processing"
    );
    let lock = store::serve_lock(&state).unwrap();
    assert!(store::serve_lock(&state).is_err());
    assert_eq!(
        store::recording(&state.lock().unwrap(), &id)
            .unwrap()
            .unwrap()["state"],
        "transcribed"
    );
    drop(lock);
    let secret = dir.path().join("secret");
    std::fs::write(&secret, b"secret").unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(secret, &link).unwrap();
    assert!(store::safe_read(&link, 100).is_err());
}

#[tokio::test]
async fn bounded_model_stream_and_long_transcript_are_safe() {
    use axum::{
        body::{Body, Bytes},
        response::Response,
    };
    let router = Router::new().route(
        "/v1/transcribe",
        post(|| async {
            let chunks =
                (0..5).map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; 1024 * 1024])));
            Response::new(Body::from_stream(futures_util::stream::iter(chunks)))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "test".into(),
        processor_url: url,
        processor_key: "test".into(),
        asr_ca_pem: None,
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    upload(&h, id, "task", b"fixture")
        .await
        .error_for_status()
        .unwrap();
    worker::run_once(h.state.clone()).await.unwrap();
    let value = store::recording(&h.state.lock().unwrap(), &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(value["state"], "failed");
    assert_eq!(value["error"]["code"], "INVALID_DATA");
    server.abort();

    let transcript = "я".repeat(40_000);
    let expected = transcript.clone();
    let router = Router::new().route(
        "/v1/transcribe",
        post(move || {
            let text = transcript.clone();
            async move {
                Json(json!({"text":text,"language":"ru","model":"medium","duration_seconds":120.0}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "test".into(),
        processor_url: url,
        processor_key: "test".into(),
        asr_ca_pem: None,
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    upload(&h, id, "task", b"fixture")
        .await
        .error_for_status()
        .unwrap();
    worker::run_once(h.state.clone()).await.unwrap();
    worker::run_once(h.state.clone()).await.unwrap();
    let value = store::recording(&h.state.lock().unwrap(), &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(value["state"], "failed");
    assert_eq!(value["error"]["code"], "TRANSCRIPT_TOO_LARGE");
    assert_eq!(value["transcript"], expected);
    server.abort();
}

#[tokio::test]
async fn api_documentation_is_public_and_data_remains_protected() {
    let h = harness(None).await;
    for path in ["/docs", "/docs/"] {
        let response = client()
            .get(format!("{}{path}", h.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        let html = response.text().await.unwrap();
        assert!(html.contains("/openapi.json"));
        assert!(!html.contains(&h.key));
        assert!(!html.contains(&h.database.to_string()));
    }
    let response = client()
        .get(format!("{}/openapi.json", h.base))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let spec: Value = response.json().await.unwrap();
    assert_eq!(spec["openapi"], "3.0.3");
    assert!(spec["paths"]["/v1/sync"]["post"].is_object());
    assert!(spec["components"]["schemas"]["Task"].is_object());
    let serialized = serde_json::to_string(&spec).unwrap();
    assert!(!serialized.contains(&h.key));
    assert!(!serialized.contains(&h.database.to_string()));
    let response = client()
        .get(format!("{}/v1/snapshot", h.base))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "UNAUTHORIZED"
    );
}

#[tokio::test]
async fn prolonged_model_outages_resume_each_stage_and_create_only_one_task() {
    let asr_offline = Arc::new(AtomicUsize::new(1));
    let llm_offline = Arc::new(AtomicUsize::new(1));
    let asr_calls = Arc::new(AtomicUsize::new(0));
    let llm_calls = Arc::new(AtomicUsize::new(0));
    let asr_control = asr_offline.clone();
    let llm_control = llm_offline.clone();
    let asr_count = asr_calls.clone();
    let llm_count = llm_calls.clone();
    let router = Router::new()
        .route(
            "/v1/transcribe",
            post(move || {
                let offline = asr_control.clone();
                let count = asr_count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    if offline.load(Ordering::SeqCst) != 0 {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"error":"offline"})),
                        );
                    }
                    (
                        StatusCode::OK,
                        Json(json!({"text":"Сохранённая расшифровка"})),
                    )
                }
            }),
        )
        .route(
            "/v2/process",
            post(move |Json(input): Json<Value>| {
                let offline = llm_control.clone();
                let count = llm_count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(input["text"], "Сохранённая расшифровка");
                    if offline.load(Ordering::SeqCst) != 0 {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"error":"offline"})),
                        );
                    }
                    (StatusCode::OK, Json(json!({"mode":"task","title":"Название задачи","description":"Сохранённая расшифровка","model":"fixture","prompt_version":"test","mock":false})))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let model_server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "test".into(),
        processor_url: url,
        processor_key: "test".into(),
        asr_ca_pem: None,
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    assert_eq!(upload(&h, id, "task", b"fixture").await.status(), 201);
    for (stage, queued, calls) in [
        ("asr", "accepted", &asr_calls),
        ("llm", "transcribed", &llm_calls),
    ] {
        for attempt in 1..=7 {
            assert!(worker::run_once(h.state.clone()).await.unwrap());
            let recording = store::recording(&h.state.lock().unwrap(), &id.to_string())
                .unwrap()
                .unwrap();
            assert_eq!(recording["state"], queued);
            assert_eq!(calls.load(Ordering::SeqCst), attempt);
            assert!(!worker::run_once(h.state.clone()).await.unwrap());
            h.state
                .lock()
                .unwrap()
                .execute(
                    "UPDATE recordings SET next_attempt=0 WHERE id=?1",
                    [id.to_string()],
                )
                .unwrap();
        }
        if stage == "asr" {
            asr_offline.store(0, Ordering::SeqCst);
            assert!(worker::run_once(h.state.clone()).await.unwrap());
        }
    }
    llm_offline.store(0, Ordering::SeqCst);
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(asr_calls.load(Ordering::SeqCst), 8);
    assert_eq!(llm_calls.load(Ordering::SeqCst), 8);
    let recording = store::recording(&h.state.lock().unwrap(), &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(recording["state"], "ready");
    assert_eq!(recording["transcript"], "Сохранённая расшифровка");
    let records = store::records(&h.state.lock().unwrap()).unwrap();
    let tasks: Vec<_> = records.iter().filter(|r| r.kind == "task").collect();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].value["title"], "Название задачи");
    assert_eq!(tasks[0].value["description"], "Сохранённая расшифровка");
    assert_eq!(upload(&h, id, "task", b"fixture").await.status(), 200);
    assert!(!worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(
        store::records(&h.state.lock().unwrap())
            .unwrap()
            .iter()
            .filter(|r| r.kind == "task")
            .count(),
        1
    );
    model_server.abort();
}

#[tokio::test]
async fn optional_processing_asr_only_preserves_transcripts_and_resumes_after_reopen() {
    let asr_calls = Arc::new(AtomicUsize::new(0));
    let llm_calls = Arc::new(AtomicUsize::new(0));
    let asr_count = asr_calls.clone();
    let llm_count = llm_calls.clone();
    let router = Router::new()
        .route(
            "/v1/transcribe",
            post(move || {
                let calls = asr_count.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"text":"Сохранённая расшифровка"}))
                }
            }),
        )
        .route(
            "/v2/process",
            post(move |Json(input): Json<Value>| {
                let calls = llm_count.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(input["text"], "Сохранённая расшифровка");
                    Json(json!({"mode":"task","title":"Готовая задача","description":"Сохранённая расшифровка","model":"fixture","prompt_version":"test","mock":false}))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let model_server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "fixture-asr-key".into(),
        processor_url: String::new(),
        processor_key: String::new(),
        asr_ca_pem: None,
        ..Models::default()
    }))
    .await;
    let ids = [Uuid::from_u128(1), Uuid::from_u128(2)];
    for id in ids {
        assert_eq!(upload(&h, id, "task", b"fixture").await.status(), 201);
        assert!(worker::run_once(h.state.clone()).await.unwrap());
    }
    // The oldest LLM-stage job must not prevent a newer ASR job from running.
    assert_eq!(asr_calls.load(Ordering::SeqCst), 2);
    assert_eq!(llm_calls.load(Ordering::SeqCst), 0);
    for _ in 0..3 {
        assert!(!worker::run_once(h.state.clone()).await.unwrap());
    }
    for id in ids {
        let db = h.state.lock().unwrap();
        let record = store::recording(&db, &id.to_string()).unwrap().unwrap();
        assert_eq!(record["state"], "transcribed");
        assert_eq!(record["transcript"], "Сохранённая расшифровка");
        assert!(record["error"].is_null());
        let attempts: i64 = db
            .query_row(
                "SELECT attempts FROM recordings WHERE id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(attempts, 0);
    }
    // A row paused by the removed direct v2 adapter is retained and becomes
    // eligible for the new processor; no ASR replay or queue reset is needed.
    h.state
        .lock()
        .unwrap()
        .execute("UPDATE recordings SET blocked_protocol='v2'", [])
        .unwrap();
    let root = h.state.root.clone();
    h.server.abort();
    let _ = (&mut h.server).await;
    // Opening the same persisted database with LLM enabled simulates a reconfigured restart.
    h.state = State::open(
        root,
        Some(Models {
            asr_url: url.clone(),
            asr_key: "fixture-asr-key".into(),
            processor_url: url,
            processor_key: "fixture-llm-key".into(),
            asr_ca_pem: None,
            ..Models::default()
        }),
    )
    .unwrap();
    for id in ids {
        assert!(worker::run_once(h.state.clone()).await.unwrap());
        let record = store::recording(&h.state.lock().unwrap(), &id.to_string())
            .unwrap()
            .unwrap();
        assert_eq!(record["state"], "ready");
        assert_eq!(
            std::fs::read(h.state.root.join("audio").join(format!("{id}.mp3"))).unwrap(),
            b"fixture"
        );
    }
    assert!(!worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(asr_calls.load(Ordering::SeqCst), 2);
    assert_eq!(llm_calls.load(Ordering::SeqCst), 2);
    let tasks: Vec<_> = store::records(&h.state.lock().unwrap())
        .unwrap()
        .into_iter()
        .filter(|r| r.kind == "task")
        .collect();
    assert_eq!(tasks.len(), 2);
    for task in tasks {
        assert_eq!(task.value["title"], "Готовая задача");
        assert_eq!(task.value["description"], "Сохранённая расшифровка");
    }
    model_server.abort();
}

#[tokio::test]
async fn optional_processing_llm_only_skips_new_audio_and_processes_saved_transcript() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let router = Router::new().route(
        "/v2/process",
        post(move |Json(input): Json<Value>| {
            let count = count.clone();
            async move {
                count.fetch_add(1, Ordering::SeqCst);
                assert_eq!(input["text"], "Ранее сохранённый текст");
                Json(json!({"mode":"task","title":"Восстановленная задача","description":"Ранее сохранённый текст","model":"fixture","prompt_version":"test","mock":false}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let model_server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let h = harness(Some(Models {
        asr_url: String::new(),
        asr_key: String::new(),
        processor_url: url,
        processor_key: "fixture-key".into(),
        asr_ca_pem: None,
        ..Models::default()
    }))
    .await;
    let audio = Uuid::from_u128(1);
    let transcribed = Uuid::from_u128(2);
    assert_eq!(upload(&h, audio, "task", b"first").await.status(), 201);
    assert_eq!(
        upload(&h, transcribed, "task", b"second").await.status(),
        201
    );
    h.state.lock().unwrap().execute("UPDATE recordings SET state='transcribed',stage='llm',transcript='Ранее сохранённый текст' WHERE id=?1", [transcribed.to_string()]).unwrap();
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    assert!(!worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let db = h.state.lock().unwrap();
    assert_eq!(
        store::recording(&db, &audio.to_string()).unwrap().unwrap()["state"],
        "accepted"
    );
    assert_eq!(
        store::recording(&db, &transcribed.to_string())
            .unwrap()
            .unwrap()["state"],
        "ready"
    );
    let attempts: i64 = db
        .query_row(
            "SELECT attempts FROM recordings WHERE id=?1",
            [audio.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(attempts, 0);
    assert_eq!(
        store::records(&db)
            .unwrap()
            .iter()
            .filter(|r| r.kind == "task")
            .count(),
        1
    );
    model_server.abort();
}

#[tokio::test]
async fn processor_structured_task_retains_transcript_and_does_not_overwrite_existing_task() {
    let router=Router::new()
        .route("/v1/transcribe",post(||async{Json(json!({"text":"исходная надиктованная задача"}))}))
        .route("/v2/process",post(|Json(value):Json<Value>|async move {
            assert_eq!(value["mode"],"task");
            Uuid::parse_str(value["recording_id"].as_str().unwrap()).unwrap();
            Uuid::parse_str(value["request_id"].as_str().unwrap()).unwrap();
            assert_eq!(value["text"],"исходная надиктованная задача");
            Json(json!({"mode":"task","title":"Название задачи","description":"Структурированное описание.\nВторая строка.","model":"phi4","prompt_version":"sha256:test","mock":false}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let h = harness(Some(Models {
        asr_url: url.clone(),
        asr_key: "key".into(),
        processor_url: url,
        processor_key: "key".into(),
        shared_gpu: true,
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    assert_eq!(upload(&h, id, "task", b"synthetic mp3").await.status(), 201);
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    // Fail the final write after task/order insertion: the whole publication rolls back.
    h.state.lock().unwrap().execute_batch("CREATE TRIGGER reject_ready BEFORE UPDATE OF state ON recordings WHEN NEW.state='ready' BEGIN SELECT RAISE(ABORT,'synthetic storage failure'); END;").unwrap();
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    {
        let db = h.state.lock().unwrap();
        let retained = store::recording(&db, &id.to_string()).unwrap().unwrap();
        assert_eq!(retained["state"], "transcribed");
        assert!(retained["result_title"].is_null());
        assert_eq!(
            store::records(&db)
                .unwrap()
                .iter()
                .filter(|r| r.kind == "task")
                .count(),
            0
        );
        assert!(
            store::record(&db, "order", &h.project.to_string())
                .unwrap()
                .is_none()
        );
        db.execute_batch("DROP TRIGGER reject_ready; UPDATE recordings SET next_attempt=0;")
            .unwrap();
    }
    assert!(!worker::run_once(h.state.clone()).await.unwrap()); // close failed finite round
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    let result = store::recording(&h.state.lock().unwrap(), &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(result["state"], "ready");
    assert_eq!(result["transcript"], "исходная надиктованная задача");
    assert_eq!(result["result_title"], "Название задачи");
    assert_eq!(result["result_description"], result["result_text"]);
    assert_eq!(result["result_model"], "phi4");
    assert_eq!(result["result_prompt_version"], "sha256:test");
    let key = format!("{}/{}", h.project, result["task_id"].as_str().unwrap());
    {
        let db = h.state.lock().unwrap();
        let mut task = store::record(&db, "task", &key).unwrap().unwrap().value;
        assert_eq!(task["title"], result["result_title"]);
        assert_eq!(task["description"], result["result_description"]);
        task["description"] = json!("User edit after publication");
        store::put(&db, "task", &key, &task).unwrap();
        // Replayed processing after publication must preserve user edits and ordering.
        db.execute(
            "UPDATE recordings SET state='transcribed',stage='llm' WHERE id=?1",
            [id.to_string()],
        )
        .unwrap();
    }
    assert!(!worker::run_once(h.state.clone()).await.unwrap()); // close previous finite round
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    let db = h.state.lock().unwrap();
    assert_eq!(
        store::record(&db, "task", &key).unwrap().unwrap().value["description"],
        "User edit after publication"
    );
    assert_eq!(
        store::records(&db)
            .unwrap()
            .iter()
            .filter(|r| r.kind == "task")
            .count(),
        1
    );
    assert_eq!(
        store::record(&db, "order", &h.project.to_string())
            .unwrap()
            .unwrap()
            .value["ids"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.abort();
}

#[tokio::test]
async fn processor_invalid_outputs_retry_without_publishing_or_losing_transcript() {
    for payload in [
        json!({"mode":"task","title":"x".repeat(301),"description":"body","model":"phi4","prompt_version":"p","mock":false}),
        json!({"mode":"task","title":"title","description":"x".repeat(65537),"model":"phi4","prompt_version":"p","mock":false}),
        json!({"mode":"task","title":"title","description":"body","model":"phi4","prompt_version":"p","mock":true}),
        json!({"padding":"x".repeat(524289)}),
    ] {
        let router = Router::new().route(
            "/v2/process",
            post(move || {
                let payload = payload.clone();
                async move { Json(payload) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let h = harness(Some(Models {
            processor_url: url,
            processor_key: "key".into(),
            ..Models::default()
        }))
        .await;
        let id = Uuid::new_v4();
        assert_eq!(upload(&h, id, "task", b"synthetic mp3").await.status(), 201);
        h.state.lock().unwrap().execute("UPDATE recordings SET state='transcribed',stage='llm',transcript='original' WHERE id=?1",[id.to_string()]).unwrap();
        assert!(worker::run_once(h.state.clone()).await.unwrap());
        let db = h.state.lock().unwrap();
        let record = store::recording(&db, &id.to_string()).unwrap().unwrap();
        assert_eq!(record["state"], "transcribed");
        assert_eq!(record["transcript"], "original");
        assert_eq!(record["error"]["code"], "INVALID_MODEL_OUTPUT");
        assert_eq!(record["error"]["retryable"], true);
        assert!(record["result_title"].is_null());
        assert_eq!(
            store::records(&db)
                .unwrap()
                .iter()
                .filter(|r| r.kind == "task")
                .count(),
            0
        );
        server.abort();
    }
}
