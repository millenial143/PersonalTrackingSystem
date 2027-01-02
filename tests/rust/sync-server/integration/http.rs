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
        recurrence_bases: Default::default(),
        accepted_move_seq: None,
        move_v1: None,
        requires_instruction_modules: None,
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
    store::sync(&mut state.lock().unwrap(), &device, request, false).unwrap();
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

#[tokio::test]
async fn diary_assets_and_settings_have_durable_cas_receipts_and_roles() {
    let h = harness(None).await;
    let c = client();
    let config_url = format!("{}/v1/processing/config", h.base);
    assert_eq!(
        c.get(&config_url)
            .bearer_auth(&h.mobile)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let current: Value = c
        .get(&config_url)
        .bearer_auth(&h.key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        current["config"]["diary_types"].as_array().unwrap().len(),
        4
    );
    let types: Value = c
        .get(format!("{}/v1/diary/types", h.base))
        .bearer_auth(&h.mobile)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(types["types"].as_array().unwrap().len(), 4);
    assert!(types.to_string().find("prompt").is_none());
    let mut config = current["config"].clone();
    config["task_prompt"] = json!("private task prompt {}");
    let change =
        json!({"request_id":Uuid::new_v4(),"expected_etag":current["etag"],"config":config});
    let first: Value = c
        .put(&config_url)
        .bearer_auth(&h.key)
        .json(&change)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(first["etag"], current["etag"]);
    let replay: Value = c
        .put(&config_url)
        .bearer_auth(&h.key)
        .json(&change)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first, replay);
    let mut stale = change.clone();
    stale["request_id"] = json!(Uuid::new_v4());
    let conflict = c
        .put(&config_url)
        .bearer_auth(&h.key)
        .json(&stale)
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), 409);
    assert_eq!(conflict.json::<Value>().await.unwrap()["current"], first);
    let id = Uuid::new_v4();
    let request = Uuid::new_v4();
    let url = format!("{}/v1/diary/assets/{id}", h.base);
    let params = [
        ("request_id", request.to_string()),
        ("base_revision", "0".into()),
        ("path", "Notes/Тест заметки.md".into()),
    ];
    let create = || {
        c.put(&url)
            .bearer_auth(&h.key)
            .query(&params)
            .body("# Привет\n")
    };
    let response = create().send().await.unwrap();
    assert_eq!(response.status(), 200);
    let meta: Value = response.json().await.unwrap();
    assert_eq!(meta["file"]["revision"], 1);
    assert_eq!(
        create()
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        meta
    );
    let raw = c
        .get(&url)
        .bearer_auth(&h.key)
        .query(&[("revision", 1)])
        .send()
        .await
        .unwrap();
    assert_eq!(raw.text().await.unwrap(), "# Привет\n");
    assert_eq!(
        std::fs::read_to_string(h.state.root.join("diary/Notes/Тест заметки.md")).unwrap(),
        "# Привет\n"
    );
    let stale = c
        .put(&url)
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "0".into()),
            ("path", "Notes/Тест заметки.md".into()),
        ])
        .body("other")
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), 409);
    assert_eq!(
        stale.json::<Value>().await.unwrap()["current"],
        meta["file"]
    );
    for path in [
        "../escape",
        "/absolute",
        "Notes/../escape",
        "Notes//empty",
        "Notes/./dot",
        "Notes\\escape",
    ] {
        let response = c
            .put(format!("{}/v1/diary/assets/{}", h.base, Uuid::new_v4()))
            .bearer_auth(&h.key)
            .query(&[
                ("request_id", Uuid::new_v4().to_string()),
                ("base_revision", "0".into()),
                ("path", path.into()),
            ])
            .body("bad")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 422, "{path}");
    }
    std::os::unix::fs::symlink(h._dir.path(), h.state.root.join("diary/link")).unwrap();
    let bad = c
        .put(format!("{}/v1/diary/assets/{}", h.base, Uuid::new_v4()))
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "0".into()),
            ("path", "link/escape".into()),
        ])
        .body("bad")
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 422);
}

#[tokio::test]
async fn diary_pipeline_preserves_sources_renders_backlinks_and_never_duplicates() {
    let calls = Arc::new(AtomicUsize::new(0));
    let captured = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let count = calls.clone();
    let seen = captured.clone();
    let mocks=Router::new().route("/health",axum::routing::get(||async{Json(json!({"capabilities":{"diary":true}}))})).route("/v1/transcribe",post(||async{Json(json!({"text":"исходная расшифровка"}))})).route("/v2/process",post(move|Json(input):Json<Value>|{let count=count.clone();let seen=seen.clone();async move {count.fetch_add(1,Ordering::SeqCst);seen.lock().unwrap().push(input.clone());assert_eq!(input["mode"],"diary");assert_eq!(input["diary_type"],"diary");assert!(input["prompts"]["correct"].is_string());Json(json!({"mode":"diary","title":"Работа / C++","text":"Исправленный текст.","themes":["C++","Работа","Работа"],"model":"fixture","prompt_version":"sha256:both-prompts","mock":false}))}}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, mocks).await.unwrap() });
    let h = harness(Some(Models {
        asr_url: base.clone(),
        asr_key: "asr".into(),
        processor_url: base,
        processor_key: "llm".into(),
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    let response = upload(&h, id, "diary", b"fake audio fixture").await;
    assert_eq!(response.status(), 201);
    assert_eq!(
        std::fs::read(h.state.root.join(format!("diary/Recordings/{id}.mp3"))).unwrap(),
        b"fake audio fixture"
    );
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(
        std::fs::read_to_string(h.state.root.join(format!("diary/Texts/{id}.txt"))).unwrap(),
        "исходная расшифровка"
    );
    // Disabling a type removes it from future selection without stranding
    // an already accepted recording; deleting a used type is rejected.
    let mut config = pts_sync_server::diary::config(&h.state.lock().unwrap()).unwrap();
    let etag = pts_sync_server::diary::envelope(&config).unwrap()["etag"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut deleted = config.clone();
    deleted.diary_types.retain(|t| t.id != "diary");
    assert!(
        pts_sync_server::diary::set_config(&h.state, &h.device, Uuid::new_v4(), &etag, deleted)
            .is_err()
    );
    config
        .diary_types
        .iter_mut()
        .find(|t| t.id == "diary")
        .unwrap()
        .enabled = false;
    pts_sync_server::diary::set_config(&h.state, &h.device, Uuid::new_v4(), &etag, config).unwrap();
    assert_eq!(
        upload(&h, Uuid::new_v4(), "diary", b"new recording")
            .await
            .status(),
        422
    );
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    assert!(!worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let files = pts_sync_server::diary::list(&h.state, &h.state.lock().unwrap()).unwrap();
    assert_eq!(files["files"].as_array().unwrap().len(), 5);
    let note = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "note")
        .unwrap();
    let note_text = std::fs::read_to_string(
        h.state
            .root
            .join("diary")
            .join(note["path"].as_str().unwrap()),
    )
    .unwrap();
    assert!(note_text.contains("Исправленный текст."));
    assert!(note_text.contains("10.12.2026"));
    let recording = store::recording(&h.state.lock().unwrap(), &id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(recording["state"], "ready");
    assert_eq!(recording["transcript"], "исходная расшифровка");
    // Replayed publication recovers projections but creates no page/backlink version.
    let result = json!({"title":"ignored retry","text":"ignored retry","themes":["ignored"],"model":"fixture","prompt_version":"same"});
    pts_sync_server::diary::publish(&h.state, &id.to_string(), &result).unwrap();
    assert_eq!(
        pts_sync_server::diary::list(&h.state, &h.state.lock().unwrap()).unwrap(),
        files
    );
    let retry = upload(&h, id, "diary", b"fake audio fixture").await;
    assert_eq!(retry.status(), 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn asset_projection_failure_recovers_durable_receipt_and_rename() {
    let h = harness(None).await;
    let c = client();
    let id = Uuid::new_v4();
    let url = format!("{}/v1/diary/assets/{id}", h.base);
    // Parent obstruction appears after path validation. Metadata/receipt commits
    // first; the exact retry after removing it repairs the pending projection.
    std::fs::write(h.state.root.join("diary/Blocked"), b"obstruction").unwrap();
    let request = Uuid::new_v4();
    let query = [
        ("request_id", request.to_string()),
        ("base_revision", "0".into()),
        ("path", "Blocked/Запись.md".into()),
    ];
    let failed = c
        .put(&url)
        .bearer_auth(&h.key)
        .query(&query)
        .body("preserved body")
        .send()
        .await
        .unwrap();
    assert_eq!(failed.status(), 503);
    assert_eq!(
        pts_sync_server::diary::asset(&h.state.lock().unwrap(), &id.to_string())
            .unwrap()
            .unwrap()["revision"],
        1
    );
    std::fs::remove_file(h.state.root.join("diary/Blocked")).unwrap();
    let recovered = c
        .put(&url)
        .bearer_auth(&h.key)
        .query(&query)
        .body("preserved body")
        .send()
        .await
        .unwrap();
    assert_eq!(recovered.status(), 200);
    assert_eq!(
        recovered.json::<Value>().await.unwrap()["file"]["revision"],
        1
    );
    let renamed = c
        .put(&url)
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "1".into()),
            ("path", "Notes/Новое имя.md".into()),
        ])
        .body("updated body")
        .send()
        .await
        .unwrap();
    assert_eq!(renamed.status(), 200);
    assert!(!h.state.root.join("diary/Blocked/Запись.md").exists());
    assert_eq!(
        std::fs::read_to_string(h.state.root.join("diary/Notes/Новое имя.md")).unwrap(),
        "updated body"
    );
    let deleted = c
        .put(&url)
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "2".into()),
            ("path", "Notes/Новое имя.md".into()),
            ("deleted", "true".into()),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 200);
    assert_eq!(
        c.get(&url)
            .bearer_auth(&h.key)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert!(!h.state.root.join("diary/Notes/Новое имя.md").exists());
    assert_eq!(
        h.state
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM diary_asset_versions WHERE id=?1",
                [id.to_string()],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        3
    );
}

#[tokio::test]
async fn accepted_diary_waits_without_attempts_then_activates_when_processor_supports_it() {
    use std::sync::atomic::AtomicBool;
    let supported = Arc::new(AtomicBool::new(false));
    let flag = supported.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let mocks=Router::new().route("/health",axum::routing::get(move||{let flag=flag.clone();async move{Json(json!({"capabilities":{"diary":flag.load(Ordering::SeqCst)}}))}})).route("/v2/process",post(move|Json(_):Json<Value>|{let calls=calls.clone();async move{calls.fetch_add(1,Ordering::SeqCst);Json(json!({"mode":"diary","title":"Отложенная запись","text":"Готовый текст","themes":["Fixture"],"model":"fixture","prompt_version":"both","mock":false}))}}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, mocks).await.unwrap() });
    let h = harness(Some(Models {
        processor_url: base,
        processor_key: "llm".into(),
        ..Models::default()
    }))
    .await;
    let id = Uuid::new_v4();
    assert_eq!(upload(&h, id, "diary", b"audio").await.status(), 201);
    h.state.lock().unwrap().execute("UPDATE recordings SET state='transcribed',stage='llm',transcript='Исходный текст',blocked_protocol='processor' WHERE id=?1",[id.to_string()]).unwrap();
    for _ in 0..3 {
        assert!(!worker::run_once(h.state.clone()).await.unwrap());
    }
    assert_eq!(
        h.state
            .lock()
            .unwrap()
            .query_row(
                "SELECT attempts FROM recordings WHERE id=?1",
                [id.to_string()],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(count.load(Ordering::SeqCst), 0);
    supported.store(true, Ordering::SeqCst);
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(
        store::recording(&h.state.lock().unwrap(), &id.to_string())
            .unwrap()
            .unwrap()["state"],
        "ready"
    );
    server.abort();
}

#[tokio::test]
async fn encoded_theme_labels_roundtrip_and_existing_user_links_are_preserved() {
    let h = harness(None).await;
    let custom_id = Uuid::new_v4().to_string();
    let custom = "Пользовательская тема";
    {
        let mut db = h.state.lock().unwrap();
        let tx = db.transaction().unwrap();
        let sha = pts_sync_server::diary::store_blob(
            &h.state,
            b"user-owned content without trailing newline",
        )
        .unwrap();
        pts_sync_server::diary::put_asset(
            &h.state,
            &tx,
            &custom_id,
            &format!("Links/{custom}.md"),
            &sha,
            43,
            "note",
            None,
            false,
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let result = json!({"title":"C# / анализ^","text":"Полный текст.","themes":["C#","План / чай",custom],"model":"fixture","prompt_version":"both"});
    let mut ids = Vec::new();
    for _ in 0..2 {
        let id = Uuid::new_v4().to_string();
        h.state.lock().unwrap().execute("INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage,transcript) VALUES(?1,'diary','2026-12-10T00:00:00Z','hash',1,'transcribed','llm','original')",[&id]).unwrap();
        pts_sync_server::diary::publish(&h.state, &id, &result).unwrap();
        ids.push(id);
        assert_eq!(
            pts_sync_server::diary::known_themes(&h.state.lock().unwrap()).unwrap(),
            vec!["C#", "План / чай", custom]
        );
    }
    let files = pts_sync_server::diary::list(&h.state, &h.state.lock().unwrap()).unwrap();
    let rows = files["files"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .filter(|v| v["path"].as_str().unwrap().starts_with("Links/"))
            .count(),
        3
    );
    assert_eq!(
        rows.iter()
            .filter(|v| v["kind"] == "note" && v["recording_id"].is_string())
            .count(),
        2
    );
    let custom_text =
        std::fs::read_to_string(h.state.root.join(format!("diary/Links/{custom}.md"))).unwrap();
    assert!(custom_text.starts_with("user-owned content without trailing newline\n"));
    assert_eq!(custom_text.matches("[[").count(), 2);
    for id in ids {
        let note = rows.iter().find(|f| f["recording_id"] == id).unwrap();
        let text = std::fs::read_to_string(
            h.state
                .root
                .join("diary")
                .join(note["path"].as_str().unwrap()),
        )
        .unwrap();
        assert!(text.contains("#### Type: #diary"));
        assert!(text.contains("#### Links:\n"));
        assert!(text.contains(&format!("Audio File name: {id}.mp3")));
        assert!(text.contains("[[C%23|C#]]"));
        assert!(text.contains("Date: 10.12.2026"));
    }
}

#[tokio::test]
async fn legacy_markdown_bridges_both_apis_with_friendly_identity_and_survives_reopen() {
    let h = harness(None).await;
    let c = client();
    let recording = Uuid::new_v4().to_string();
    {
        let mut db = h.state.lock().unwrap();
        let tx = db.transaction().unwrap();
        store::publish_diary(
            &tx,
            &h.state.root,
            &recording,
            "processed",
            "original legacy text",
            "2026-12-10T00:00:00Z",
        )
        .unwrap();
        tx.commit().unwrap();
    }
    let oldlist = store::diary_list(&h.state.lock().unwrap()).unwrap();
    let old = &oldlist["files"][0];
    let id = old["id"].as_str().unwrap();
    let friendly = old["name"].as_str().unwrap();
    let manifest: Value = c
        .get(format!("{}/v1/diary/assets", h.base))
        .bearer_auth(&h.key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let asset = &manifest["files"][0];
    assert_eq!(asset["id"], id);
    assert_eq!(asset["path"], friendly);
    assert_eq!(asset["revision"], old["revision"]);
    let original = store::diary_file(&h.state.lock().unwrap(), id)
        .unwrap()
        .unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let first = original.replace("original legacy text", "edited through legacy API");
    let oldput=c.put(format!("{}/v1/diary/files/{id}",h.base)).bearer_auth(&h.key).json(&json!({"request_id":Uuid::new_v4(),"base_revision":1,"name":friendly,"text":first,"deleted":false})).send().await.unwrap();
    assert_eq!(oldput.status(), 200);
    let raw = c
        .get(format!("{}/v1/diary/assets/{id}", h.base))
        .bearer_auth(&h.key)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(raw, first);
    let second = first.replace("edited through legacy API", "edited through asset API");
    let assetput = c
        .put(format!("{}/v1/diary/assets/{id}", h.base))
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "2".into()),
            ("path", friendly.into()),
        ])
        .body(second.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(assetput.status(), 200);
    let oldget: Value = c
        .get(format!("{}/v1/diary/files/{id}", h.base))
        .bearer_auth(&h.key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(oldget["text"], second);
    assert_eq!(oldget["file"]["revision"], 3);
    let reopened = State::open(h.state.root.clone(), None).unwrap();
    let manifest = pts_sync_server::diary::list(&reopened, &reopened.lock().unwrap()).unwrap();
    assert_eq!(manifest["files"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["files"][0]["path"], friendly);
    assert_eq!(manifest["files"][0]["revision"], 3);
    assert_eq!(
        std::fs::read_to_string(reopened.root.join("diary").join(friendly)).unwrap(),
        second
    );
    // Occupied paths include their actual owner, never the requested new UUID.
    let conflict = c
        .put(format!("{}/v1/diary/assets/{}", h.base, Uuid::new_v4()))
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "0".into()),
            ("path", friendly.into()),
        ])
        .body("other")
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), 409);
    let conflict: Value = conflict.json().await.unwrap();
    assert_eq!(conflict["error"]["code"], "PATH_CONFLICT");
    assert_eq!(conflict["current"]["id"], id);
    let delete_request = Uuid::new_v4().to_string();
    let deletion = [
        ("request_id", delete_request),
        ("base_revision", "3".into()),
        ("path", friendly.into()),
        ("deleted", "true".into()),
    ];
    let deleted: Value = c
        .put(format!("{}/v1/diary/assets/{id}", h.base))
        .bearer_auth(&h.key)
        .query(&deletion)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(deleted["file"]["revision"], 4);
    assert_eq!(deleted["file"]["sha256"], hash(b""));
    let listed: Value = c
        .get(format!("{}/v1/diary/assets", h.base))
        .bearer_auth(&h.key)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["files"][0], deleted["file"]);
    let after_delete = State::open(h.state.root.clone(), None).unwrap();
    assert_eq!(
        pts_sync_server::diary::asset(&after_delete.lock().unwrap(), id)
            .unwrap()
            .unwrap(),
        deleted["file"]
    );
    let replay: Value = c
        .put(format!("{}/v1/diary/assets/{id}", h.base))
        .bearer_auth(&h.key)
        .query(&deletion)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay, deleted);
    let restored=c.put(format!("{}/v1/diary/files/{id}",h.base)).bearer_auth(&h.key).json(&json!({"request_id":Uuid::new_v4(),"base_revision":4,"name":friendly,"text":second,"deleted":false})).send().await.unwrap();
    assert_eq!(restored.status(), 200);
    assert_eq!(
        c.get(format!("{}/v1/diary/assets/{id}", h.base))
            .bearer_auth(&h.key)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        second
    );
}

#[test]
fn legacy_deleted_and_live_duplicate_names_migrate_without_changing_old_identity() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    {
        let mut db = state.lock().unwrap();
        let tx = db.transaction().unwrap();
        for kind in ["transcript", "processed"] {
            store::publish_diary(
                &tx,
                &state.root,
                "00000000-0000-0000-0000-000000000001",
                kind,
                "legacy content",
                "2026-12-10T00:00:00Z",
            )
            .unwrap();
        }
        tx.execute("UPDATE diary_files SET name='Same.md',deleted=CASE WHEN kind='transcript' THEN 1 ELSE 0 END",[]).unwrap();
        tx.commit().unwrap();
    }
    drop(state);
    let reopened = State::open(dir.path().into(), None).unwrap();
    let db = reopened.lock().unwrap();
    let list = pts_sync_server::diary::list(&reopened, &db).unwrap();
    assert_eq!(list["files"].as_array().unwrap().len(), 2);
    let live = list["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["deleted"] == false)
        .unwrap();
    assert_eq!(live["path"], "Same.md");
    let dead = list["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["deleted"] == true)
        .unwrap();
    assert_eq!(
        dead["path"],
        format!("LegacyDeleted/{}/Same.md", dead["id"].as_str().unwrap())
    );
    assert_eq!(
        store::diary_file(&db, dead["id"].as_str().unwrap())
            .unwrap()
            .unwrap()["file"]["name"],
        "Same.md"
    );
    assert!(reopened.root.join("diary/Same.md").is_file());
    drop(db);
    drop(reopened);
    let again = State::open(dir.path().into(), None).unwrap();
    assert_eq!(
        pts_sync_server::diary::list(&again, &again.lock().unwrap()).unwrap(),
        list
    );
    assert!(
        pts_sync_server::diary::safe_path(
            &again.root.join("diary"),
            &format!("Notes/{}.md", "я".repeat(130))
        )
        .is_err()
    );
}

#[test]
fn diary_reserved_sync_components_are_rejected_and_generated_stems_are_safe() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let root = state.root.join("diary");
    for path in [
        "Notes/.pts-заметка.md",
        "Links/.ltt-тема.md",
        ".pts-state/file.md",
        "Notes/.ltt-pending/file.md",
    ] {
        assert!(
            pts_sync_server::diary::safe_path(&root, path).is_err(),
            "{path}"
        );
    }
    for title in [".pts-заметка", ".ltt-заметка"] {
        let id = Uuid::new_v4().to_string();
        state.lock().unwrap().execute("INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage,transcript) VALUES(?1,'diary','2026-12-10T00:00:00Z','hash',1,'transcribed','llm','original')",[&id]).unwrap();
        let result = json!({"title":title,"text":"Текст без потери данных.","themes":[".pts-тема",".ltt-тема"],"model":"fixture","prompt_version":"both"});
        pts_sync_server::diary::publish(&state, &id, &result).unwrap();
    }
    let files = pts_sync_server::diary::list(&state, &state.lock().unwrap()).unwrap();
    assert_eq!(files["files"].as_array().unwrap().len(), 4);
    for meta in files["files"].as_array().unwrap() {
        let path = meta["path"].as_str().unwrap();
        assert!(pts_sync_server::diary::safe_path(&root, path).is_ok());
        assert!(
            path.split('/')
                .all(|c| !c.starts_with(".pts-") && !c.starts_with(".ltt-"))
        );
        assert!(root.join(path).is_file());
    }
    assert_eq!(
        pts_sync_server::diary::known_themes(&state.lock().unwrap()).unwrap(),
        vec![".ltt-тема", ".pts-тема"]
    );
}

#[tokio::test]
async fn diary_reprocess_archives_exact_edited_file_after_success_and_survives_restart() {
    let good = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = good.clone();
    let requests = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen = requests.clone();
    let model = Router::new()
        .route("/health", axum::routing::get(|| async { Json(json!({"capabilities":{"diary":true}})) }))
        .route("/v2/process", post(move |Json(input):Json<Value>| {
            let flag=flag.clone();let seen=seen.clone();async move {
                seen.lock().unwrap().push(input);
                Json(json!({"mode":"diary","title":"New title","text":"Corrected again.","themes":if flag.load(Ordering::SeqCst){vec!["New theme"]}else{vec![]},"model":"fixture","prompt_version":"new-pipeline","mock":false}))
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let model_task = tokio::spawn(async move { axum::serve(listener, model).await.unwrap() });
    let models = Models {
        processor_url: base,
        processor_key: "fixture".into(),
        ..Models::default()
    };
    let h = harness(Some(models.clone())).await;
    let id = Uuid::new_v4().to_string();
    h.state.lock().unwrap().execute("INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage,transcript) VALUES(?1,'diary','2026-12-10T00:00:00Z','hash',1,'transcribed','llm','Retained original transcript.')",[&id]).unwrap();
    let old = json!({"title":"Original title","text":"Old model text.","themes":["Old theme"],"model":"fixture","prompt_version":"old"});
    pts_sync_server::diary::publish(&h.state, &id, &old).unwrap();
    let files = pts_sync_server::diary::list(&h.state, &h.state.lock().unwrap()).unwrap();
    let note = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "note")
        .unwrap();
    let note_id = note["id"].as_str().unwrap();
    let edited = b"# My renamed note\r\n\r\nUser edits must survive exactly.\n";
    let put = client()
        .put(format!("{}/v1/diary/assets/{note_id}", h.base))
        .bearer_auth(&h.key)
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", note["revision"].to_string()),
            ("path", "Notes/Edited.md".into()),
        ])
        .body(edited.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(put.status(), 200);
    let url = format!("{}/v1/recordings/{id}/reprocess", h.base);
    let body = json!({"request_id":Uuid::new_v4()});
    assert_eq!(
        client()
            .post(&url)
            .bearer_auth(&h.mobile)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let response = client()
        .post(&url)
        .bearer_auth(&h.key)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let response: Value = response.json().await.unwrap();
    assert_eq!(response["recording"]["state"], "transcribed");
    assert_eq!(response["recording"]["result_text"], "Old model text.");
    let replay: Value = client()
        .post(&url)
        .bearer_auth(&h.key)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response, replay);
    assert_eq!(
        client()
            .post(&url)
            .bearer_auth(&h.key)
            .json(&json!({"request_id":Uuid::new_v4()}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert!(!h.state.root.join("diary/Old_pages").exists());
    // Invalid result returns to the tail with delay and retains the old file.
    assert!(worker::run_once(h.state.clone()).await.unwrap());
    assert_eq!(
        std::fs::read(h.state.root.join("diary/Notes/Edited.md")).unwrap(),
        edited
    );
    assert!(!h.state.root.join("diary/Old_pages").exists());
    let row: (i64, i64) = h
        .state
        .lock()
        .unwrap()
        .query_row(
            "SELECT attempts,next_attempt FROM recordings WHERE id=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row.0, 1);
    assert!(row.1 >= chrono::Utc::now().timestamp() + 58);
    good.store(true, Ordering::SeqCst);
    h.state
        .lock()
        .unwrap()
        .execute("UPDATE recordings SET next_attempt=0 WHERE id=?1", [&id])
        .unwrap();
    let reopened = State::open(h.state.root.clone(), Some(models)).unwrap();
    assert!(worker::run_once(reopened.clone()).await.unwrap());
    let files = pts_sync_server::diary::list(&reopened, &reopened.lock().unwrap()).unwrap();
    let archive: Vec<_> = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "archive")
        .collect();
    assert_eq!(archive.len(), 1);
    assert!(
        archive[0]["path"]
            .as_str()
            .unwrap()
            .starts_with("Old_pages/")
    );
    assert_eq!(
        std::fs::read(
            reopened
                .root
                .join("diary")
                .join(archive[0]["path"].as_str().unwrap())
        )
        .unwrap(),
        edited
    );
    let note = pts_sync_server::diary::asset(&reopened.lock().unwrap(), note_id)
        .unwrap()
        .unwrap();
    assert_eq!(note["path"], "Notes/New title 10.12.2026.md");
    assert!(!reopened.root.join("diary/Notes/Edited.md").exists());
    assert!(
        std::fs::read_to_string(
            reopened
                .root
                .join("diary")
                .join(note["path"].as_str().unwrap())
        )
        .unwrap()
        .contains("Corrected again.")
    );
    let old_link = std::fs::read_to_string(reopened.root.join("diary/Links/Old theme.md")).unwrap();
    assert!(!old_link.contains("[[Edited"));
    assert!(!old_link.contains("[[Original title"));
    assert_eq!(requests.lock().unwrap().len(), 2);
    for input in requests.lock().unwrap().iter() {
        assert_eq!(input["text"], "Retained original transcript.");
        assert_eq!(input["prompts"].as_object().unwrap().len(), 3);
    }
    let saved = store::recording(&reopened.lock().unwrap(), &id)
        .unwrap()
        .unwrap();
    assert_eq!(saved["state"], "ready");
    assert_eq!(saved["transcript"], "Retained original transcript.");
    // Successful publication replay and retrying an ACK never archive twice.
    pts_sync_server::diary::publish(&reopened, &id, &old).unwrap();
    let replay: Value = client()
        .post(&url)
        .bearer_auth(&h.key)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay, response);
    assert_eq!(
        pts_sync_server::diary::list(&reopened, &reopened.lock().unwrap()).unwrap(),
        files
    );
    model_task.abort();
}

#[test]
fn processing_config_upgrades_only_stock_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let mut old = pts_sync_server::diary::defaults();
    for kind in &mut old.diary_types {
        kind.correct_prompt =
            include_str!("../../../../services/sync-server/processor/prompts/correct.txt").into();
        kind.metadata_prompt = None;
    }
    old.diary_types[1].correct_prompt = "Custom correction {text}".into();
    old.diary_types[2].themes_prompt = "Custom themes {text}".into();
    old.diary_types[3].title_prompt = "Custom title {text}".into();
    state
        .lock()
        .unwrap()
        .execute(
            "UPDATE meta SET value=?1 WHERE key='processing_config'",
            [serde_json::to_string(&old).unwrap()],
        )
        .unwrap();
    drop(state);

    let reopened = State::open(dir.path().into(), None).unwrap();
    let mut config = pts_sync_server::diary::config(&reopened.lock().unwrap()).unwrap();
    assert_eq!(
        config.diary_types[0].metadata_prompt.as_deref(),
        Some(include_str!(
            "../../../../services/sync-server/processor/prompts/fidelity-metadata.txt"
        )),
    );
    assert_eq!(
        config.diary_types[0].correct_prompt,
        include_str!("../../../../services/sync-server/processor/prompts/fidelity-correct.txt")
    );
    assert_eq!(
        serde_json::to_value(&config.diary_types[1..]).unwrap(),
        serde_json::to_value(&old.diary_types[1..]).unwrap()
    );
    let revision = pts_sync_server::diary::envelope(&config).unwrap();
    let etag = revision["etag"].as_str().unwrap();
    config.diary_types[0].metadata_prompt = None;
    assert!(
        pts_sync_server::diary::set_config(
            &reopened,
            "fixture",
            Uuid::new_v4(),
            etag,
            config.clone()
        )
        .is_err()
    );
    config.diary_types[0].metadata_prompt = Some("Custom metadata {text}".into());
    pts_sync_server::diary::set_config(&reopened, "fixture", Uuid::new_v4(), etag, config).unwrap();
    drop(reopened);

    let again = State::open(dir.path().into(), None).unwrap();
    let config = pts_sync_server::diary::config(&again.lock().unwrap()).unwrap();
    assert_eq!(
        config.diary_types[0].metadata_prompt.as_deref(),
        Some("Custom metadata {text}")
    );
}

#[test]
fn processing_config_v1_migration_preserves_types_task_and_original_backup() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let mut old = serde_json::to_value(pts_sync_server::diary::defaults()).unwrap();
    old["schema_version"] = json!(1);
    old["task_prompt"] = json!("custom task prompt");
    let types = old["diary_types"].as_array_mut().unwrap();
    types.truncate(1);
    types[0]["name"] = json!("Custom name");
    types[0]["enabled"] = json!(false);
    types[0]["correct_prompt"] = json!("old JSON correction");
    types[0].as_object_mut().unwrap().remove("themes_prompt");
    types[0].as_object_mut().unwrap().remove("title_prompt");
    types[0]["metadata_prompt"] = json!("old JSON metadata");
    state
        .lock()
        .unwrap()
        .execute(
            "UPDATE meta SET value=?1 WHERE key='processing_config'",
            [old.to_string()],
        )
        .unwrap();
    drop(state);
    let reopened = State::open(dir.path().into(), None).unwrap();
    let config = pts_sync_server::diary::config(&reopened.lock().unwrap()).unwrap();
    assert_eq!(config.schema_version, 2);
    assert_eq!(config.task_prompt, "custom task prompt");
    assert_eq!(config.diary_types.len(), 1);
    assert_eq!(config.diary_types[0].name, "Custom name");
    assert!(!config.diary_types[0].enabled);
    assert!(config.diary_types[0].correct_prompt.contains("{text}"));
    assert!(config.diary_types[0].themes_prompt.contains("<theme>"));
    assert_eq!(
        serde_json::from_str::<Value>(
            &store::meta(&reopened.lock().unwrap(), "processing_config_v1_backup")
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        old
    );
    drop(reopened);
    let again = State::open(dir.path().into(), None).unwrap();
    assert_eq!(
        pts_sync_server::diary::config(&again.lock().unwrap())
            .unwrap()
            .schema_version,
        2
    );
}

fn move_task_value(project: Uuid, task: Uuid, parent: Option<Uuid>, title: &str) -> Value {
    let args = serde_json::from_value(json!({
        "project_id":project, "request_id":Uuid::new_v4(),
        "parent_task_id":parent, "title":title
    }))
    .unwrap();
    json!(pts_domain::Task::from_create(args, task).unwrap())
}

fn request_for_move(
    h: &Harness,
    intent: &pts_domain::task_move::Intent,
    changes: Vec<Value>,
) -> Value {
    let db = h.state.lock().unwrap();
    let snapshot = store::snapshot(&db).unwrap();
    let mut before = pts_domain::task_move::Projection::new();
    let mut revisions = std::collections::BTreeMap::new();
    for row in store::records(&db).unwrap() {
        let key = format!("{}:{}", row.kind, row.id);
        revisions.insert(key.clone(), row.revision);
        if !row.deleted {
            before.insert(key, row.value);
        }
    }
    let mut keys = std::collections::BTreeSet::new();
    for change in &changes {
        let key = format!(
            "{}:{}",
            change["kind"].as_str().unwrap(),
            change["id"].as_str().unwrap()
        );
        keys.insert(key.clone());
        if change["value"].is_null() {
            before.remove(&key);
        } else {
            before.insert(key, change["value"].clone());
        }
    }
    let plan = pts_domain::task_move::plan(&before, intent).unwrap();
    keys.extend(plan.scope);
    keys.extend([
        format!("project:{}", intent.from),
        format!("project:{}", intent.to),
    ]);
    let fences: std::collections::BTreeMap<_, _> = keys
        .into_iter()
        .map(|key| {
            let rev = revisions.get(&key).copied().unwrap_or_default();
            (key, rev)
        })
        .collect();
    json!({
        "request_id":Uuid::new_v4(), "database_id":h.database, "personal_project_id":h.personal,
        "accepted_move_seq":snapshot["move_seq"], "changes":changes,
        "move_v1":{"kind":"move","intent":intent,"members":plan.members,
            "source_order":plan.source_order,"target_order":plan.target_order,"fences":fences},
    })
}

async fn post_task_sync(h: &Harness, input: &Value, accepts_move: bool) -> (StatusCode, Value) {
    let mut request = client()
        .post(format!("{}/v1/sync", h.base))
        .bearer_auth(&h.key)
        .header("X-PTS-Recurrence-Fence", "1")
        .json(input);
    if accepts_move {
        request = request.header("X-PTS-Task-Move", "1");
    }
    let response = request.send().await.unwrap();
    (response.status(), response.json().await.unwrap())
}

#[tokio::test]
async fn task_move_gate_receipt_retirement_and_recording_follow_reverse_move() {
    let h = harness(None).await;
    let recording = Uuid::new_v4();
    let audio = b"temporary audio fixture";
    assert_eq!(upload(&h, recording, "task", audio).await.status(), 201);
    let task: Uuid = {
        let db = h.state.lock().unwrap();
        let task: String = db
            .query_row(
                "SELECT task_id FROM recordings WHERE id=?1",
                [recording.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE recordings SET state='ready',stage='done' WHERE id=?1",
            [recording.to_string()],
        )
        .unwrap();
        task.parse().unwrap()
    };
    let original = format!("{}/{}", h.project, task);
    let moved = format!("{}/{}", h.personal, task);
    let task_value = move_task_value(h.project, task, None, "From recording");
    let original_request = json!({
        "request_id":Uuid::new_v4(), "database_id":h.database, "personal_project_id":h.personal,
        "changes":[{"kind":"task", "id":original, "base_revision":0, "value":task_value}],
    });
    let old_receipt = post_task_sync(&h, &original_request, false).await;
    assert_eq!(old_receipt.0, 200);
    let intent = pts_domain::task_move::Intent {
        id: Uuid::new_v4(),
        from: h.project,
        to: h.personal,
        root: task,
        at: now(),
        links: Default::default(),
    };
    let child = Uuid::new_v4();
    let input = request_for_move(
        &h,
        &intent,
        vec![json!({
            "kind":"task", "id":format!("{}/{}", h.project, child), "base_revision":0,
            "value":move_task_value(h.project, child, Some(task), "Offline child")
        })],
    );
    let first = post_task_sync(&h, &input, true).await;
    assert_eq!(first.0, 200);
    assert_eq!(first.1["move_result"]["status"], "applied");
    assert_eq!(first.1["move_seq"], 1);
    assert_eq!(first.1["retired_task_keys"].as_array().unwrap().len(), 2);
    assert!(
        store::record(&h.state.lock().unwrap(), "task", &moved)
            .unwrap()
            .is_some_and(|r| r.value["title"] == "From recording")
    );
    let receipt = upload(&h, recording, "task", audio).await;
    assert_eq!(receipt.status(), 200);
    let receipt: Value = receipt.json().await.unwrap();
    assert_eq!(receipt["recording"]["project_id"], json!(h.project));
    assert_eq!(receipt["recording"]["task_project_id"], json!(h.personal));
    let get = client()
        .get(format!("{}/v1/snapshot", h.base))
        .bearer_auth(&h.key);
    assert_eq!(get.try_clone().unwrap().send().await.unwrap().status(), 409);
    let snapshot: Value = get
        .header("X-PTS-Task-Move", "1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(snapshot["moves"], json!([]));
    assert_eq!(snapshot["move_seq"], 1);
    let after_zero: Value = client()
        .get(format!("{}/v1/snapshot?after_move_seq=0", h.base))
        .bearer_auth(&h.key)
        .header("X-PTS-Task-Move", "1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_zero["moves"], first.1["moves"]);
    assert_eq!(
        post_task_sync(&h, &original_request, false).await,
        old_receipt
    );

    let mut stale = original_request.clone();
    stale["request_id"] = json!(Uuid::new_v4());
    assert_eq!(post_task_sync(&h, &stale, false).await.0, 409);
    let stale_receipt = post_task_sync(&h, &stale, true).await;
    assert_eq!(stale_receipt.1["move_result"]["status"], "stale");
    let source_revision = store::record(&h.state.lock().unwrap(), "task", &original)
        .unwrap()
        .unwrap()
        .revision;
    let revived = json!({
        "request_id":Uuid::new_v4(), "database_id":h.database, "personal_project_id":h.personal,
        "accepted_move_seq":1, "changes":[
            {"kind":"task", "id":original, "base_revision":source_revision, "value":task_value},
        ],
    });
    let response = post_task_sync(&h, &revived, true).await;
    assert_eq!(response.1["conflicts"][0]["reason"], "retired_task_address");

    let reverse = pts_domain::task_move::Intent {
        id: Uuid::new_v4(),
        from: h.personal,
        to: h.project,
        ..intent
    };
    let reverse = request_for_move(&h, &reverse, Vec::new());
    let last = post_task_sync(&h, &reverse, true).await;
    assert_eq!(last.1["move_result"]["status"], "applied");
    assert_eq!(last.1["move_seq"], 2);
    assert_eq!(post_task_sync(&h, &input, true).await, first);
    assert_eq!(post_task_sync(&h, &stale, true).await, stale_receipt);
    let db = h.state.lock().unwrap();
    let row = store::record(&db, "task", &original).unwrap().unwrap();
    assert!(!row.deleted);
    assert_eq!(row.value["revision"], 3);
    let info = store::recording(&db, &recording.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(info["project_id"], json!(h.project));
    assert_eq!(info["task_project_id"], json!(h.project));
}

#[tokio::test]
async fn concurrent_implicit_order_change_refuses_whole_frozen_move() {
    let h = harness(None).await;
    let root = Uuid::new_v4();
    let original = format!("{}/{}", h.project, root);
    let value = move_task_value(h.project, root, None, "Locally created before the move");
    let intent = pts_domain::task_move::Intent {
        id: Uuid::new_v4(),
        from: h.project,
        to: h.personal,
        root,
        at: now(),
        links: Default::default(),
    };
    let input = request_for_move(
        &h,
        &intent,
        vec![json!({
            "kind":"task", "id":original, "base_revision":0, "value":value,
        })],
    );
    {
        let db = h.state.lock().unwrap();
        let peer = Uuid::new_v4();
        store::put(
            &db,
            "task",
            &format!("{}/{peer}", h.personal),
            &move_task_value(h.personal, peer, None, "Concurrent task"),
        )
        .unwrap();
    }
    let before = store::snapshot(&h.state.lock().unwrap()).unwrap();
    let refusal = post_task_sync(&h, &input, true).await;
    assert_eq!(refusal.0, 200);
    assert_eq!(refusal.1["move_result"]["status"], "conflict");
    assert_eq!(refusal.1["applied"], json!([]));
    assert_eq!(store::snapshot(&h.state.lock().unwrap()).unwrap(), before);
    assert_eq!(post_task_sync(&h, &input, true).await, refusal);
    let mut invalid = input.clone();
    invalid["request_id"] = json!(Uuid::new_v4());
    let duplicate = invalid["changes"][0].clone();
    invalid["changes"].as_array_mut().unwrap().push(duplicate);
    let invalid_receipt = post_task_sync(&h, &invalid, true).await;
    assert_eq!(invalid_receipt.0, 200);
    assert_eq!(
        invalid_receipt.1["move_result"]["reason"],
        "Duplicate change"
    );
    assert_eq!(post_task_sync(&h, &invalid, true).await, invalid_receipt);
    assert_eq!(store::snapshot(&h.state.lock().unwrap()).unwrap(), before);
    let rebound = request_for_move(
        &h,
        &intent,
        vec![json!({
            "kind":"task", "id":original, "base_revision":0, "value":value,
        })],
    );
    let accepted = post_task_sync(&h, &rebound, true).await;
    assert_eq!(accepted.1["move_result"]["status"], "applied");
}

#[tokio::test]
async fn task_move_preserves_published_history_and_refuses_a_rewritten_outcome() {
    let h = harness(None).await;
    let series = Uuid::new_v4();
    let run = Uuid::new_v4();
    let series_id = format!("{}/{}", h.project, series);
    let run_id = format!("{}/{}", h.project, run);
    let completed = "2026-01-03T12:00:00Z";
    let mut master = move_task_value(h.project, series, None, "Daily task");
    master["planned_on"] = json!("2026-01-04");
    master["extensions"]["pts.recurrence"] =
        json!({"kind":"interval","every_days":1,"start_on":"2026-01-03","timezone":"Etc/UTC"});
    let mut history = move_task_value(h.project, run, None, "Daily task");
    history["status"] = json!("done");
    history["planned_on"] = json!("2026-01-03");
    for field in ["created_at", "updated_at", "completed_at"] {
        history[field] = json!(completed);
    }
    history["extensions"]["pts.recurrence_occurrence"] =
        json!({"series_id":series,"scheduled_on":"2026-01-03"});
    let publish = json!({
        "request_id":Uuid::new_v4(), "database_id":h.database, "personal_project_id":h.personal,
        "recurrence_bases":{series_id.clone():0},
        "changes":[
            {"kind":"task", "id":series_id, "base_revision":0, "value":master},
            {"kind":"task", "id":run_id, "base_revision":0, "value":history},
        ],
    });
    let published = post_task_sync(&h, &publish, true).await;
    assert_eq!(published.1["applied"].as_array().unwrap().len(), 2);
    let intent = pts_domain::task_move::Intent {
        id: Uuid::new_v4(),
        from: h.project,
        to: h.personal,
        root: series,
        at: now(),
        links: Default::default(),
    };
    let run_revision = store::record(&h.state.lock().unwrap(), "task", &run_id)
        .unwrap()
        .unwrap()
        .revision;
    let mut forged = history.clone();
    forged["outcome"] = json!("Rewritten outcome");
    let requested = request_for_move(
        &h,
        &intent,
        vec![json!({
            "kind":"task", "id":run_id, "base_revision":run_revision, "value":forged,
        })],
    );
    let refusal = post_task_sync(&h, &requested, true).await;
    assert_eq!(refusal.1["move_result"]["status"], "conflict");
    assert_eq!(refusal.1["move_seq"], 0);
    let exact = request_for_move(&h, &intent, Vec::new());
    let applied = post_task_sync(&h, &exact, true).await;
    assert_eq!(applied.1["move_result"]["status"], "applied");
    let db = h.state.lock().unwrap();
    let new_run = store::record(&db, "task", &format!("{}/{run}", h.personal))
        .unwrap()
        .unwrap()
        .value;
    history["project_id"] = json!(h.personal);
    assert_eq!(new_run, history);
    assert!(new_run.get("outcome").is_none());
    assert_eq!(
        store::record(&db, "order", &h.personal.to_string())
            .unwrap()
            .unwrap()
            .value["ids"],
        json!([series])
    );
}
