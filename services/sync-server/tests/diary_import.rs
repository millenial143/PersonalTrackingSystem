use pts_sync_server::{State, api, diary, store};
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
async fn desktop_import_adopts_files_and_preserves_receipt_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let id = Uuid::new_v4().to_string();
    let unrelated = Uuid::new_v4();
    let txt = Uuid::new_v4().to_string();
    let audio = Uuid::new_v4().to_string();
    let desktop;
    let mobile;
    {
        let db = state.lock().unwrap();
        desktop = store::issue_key(&db, "desk", "desktop").unwrap().1;
        mobile = store::issue_key(&db, "phone", "mobile").unwrap().1;
        for (file_id, path, kind, body) in [
            (
                txt.clone(),
                format!("Texts/{id}.txt"),
                "text",
                "existing transcript",
            ),
            (
                audio.clone(),
                format!("Recordings/{id}.mp3"),
                "audio",
                "ID3 synthetic",
            ),
            (
                Uuid::new_v4().to_string(),
                format!("Texts/{unrelated}.txt"),
                "text",
                "missing audio",
            ),
            (
                Uuid::new_v4().to_string(),
                "Notes/Existing.md".into(),
                "note",
                "# Existing user note",
            ),
        ] {
            let sha = diary::store_blob(&state, body.as_bytes()).unwrap();
            diary::put_asset(
                &state,
                &db,
                &file_id,
                &path,
                &sha,
                body.len() as u64,
                kind,
                None,
                false,
            )
            .unwrap();
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/v1/diary/import-transcripts",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(axum::serve(listener, api::router(state.clone())).into_future());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let request = json!({"request_id":Uuid::new_v4(),"diary_type":"thought"});
    let send = |key: &str, body: &Value| client.post(&url).bearer_auth(key).json(body).send();
    assert_eq!(send(&mobile, &request).await.unwrap().status(), 403);
    let response: Value = send(&desktop, &request)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response, json!({"queued":1,"skipped":1}));
    assert_eq!(
        send(&desktop, &request)
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        response
    );
    assert_eq!(
        send(
            &desktop,
            &json!({"request_id":request["request_id"],"diary_type":"idea"})
        )
        .await
        .unwrap()
        .status(),
        409
    );
    let next = json!({"request_id":Uuid::new_v4(),"diary_type":"thought"});
    assert_eq!(
        send(&desktop, &next)
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"queued":0,"skipped":2})
    );
    server.abort();
    let _ = server.await;
    drop(state);

    let reopened = State::open(dir.path().into(), None).unwrap();
    let db = reopened.lock().unwrap();
    let recording = store::recording(&db, &id).unwrap().unwrap();
    assert_eq!(recording["diary_type"], "thought");
    assert_eq!(recording["state"], "transcribed");
    assert_eq!(recording["transcript"], "existing transcript");
    assert_eq!(
        db.query_row("SELECT stage FROM recordings WHERE id=?1", [&id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "llm"
    );
    for asset_id in [audio, txt] {
        let meta = diary::asset(&db, &asset_id).unwrap().unwrap();
        assert_eq!(meta["recording_id"], id);
        assert_eq!(meta["revision"], 2);
    }
    assert_eq!(
        std::fs::read(dir.path().join("audio").join(format!("{id}.mp3"))).unwrap(),
        b"ID3 synthetic"
    );
    assert!(
        store::recording(&db, &unrelated.to_string())
            .unwrap()
            .is_none()
    );
    drop(db);
    diary::publish(
        &reopened,
        &id,
        &json!({
            "title":"Existing",
            "text":"Processed transcript",
            "themes":["Synthetic theme"],
            "model":"fixture",
            "prompt_version":"fixture"
        }),
    )
    .unwrap();
    let notes = dir.path().join("diary/Notes");
    assert_eq!(
        std::fs::read_to_string(notes.join("Existing.md")).unwrap(),
        "# Existing user note"
    );
    let new_note = std::fs::read_to_string(notes.join(format!("Existing {id}.md"))).unwrap();
    assert!(new_note.contains("Processed transcript"));
    assert!(new_note.contains(&format!("Text File name: {id}.txt")));
}

#[tokio::test]
async fn import_restores_metadata_only_for_the_matching_audio() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let id = Uuid::new_v4().to_string();
    let audio_body = b"ID3 synthetic";
    let key = {
        let db = state.lock().unwrap();
        for (path, kind, body) in [
            (format!("Texts/{id}.txt"), "text", &b"transcript"[..]),
            (format!("Recordings/{id}.mp3"), "audio", &audio_body[..]),
        ] {
            let sha = diary::store_blob(&state, body).unwrap();
            diary::put_asset(
                &state,
                &db,
                &Uuid::new_v4().to_string(),
                &path,
                &sha,
                body.len() as u64,
                kind,
                None,
                false,
            )
            .unwrap();
        }
        store::issue_key(&db, "desk", "desktop").unwrap().1
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/v1/diary/import-transcripts",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(axum::serve(listener, api::router(state.clone())).into_future());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let send = |body: &Value| client.post(&url).bearer_auth(&key).json(body).send();
    let request = |sha: String, date: &str| {
        json!({
            "request_id": Uuid::new_v4(),
            "diary_type": "diary",
            "metadata": {
                (&id): {"audio_sha256": sha, "diary_type": "thought", "diary_date": date}
            }
        })
    };

    let bad_date = request(pts_sync_server::hash(audio_body), "2026-02-30");
    assert_eq!(send(&bad_date).await.unwrap().status(), 422);
    let bad_sha = request("0".repeat(64), "2026-02-28");
    assert_eq!(
        send(&bad_sha).await.unwrap().json::<Value>().await.unwrap(),
        json!({"queued": 0, "skipped": 1})
    );
    let good = request(pts_sync_server::hash(audio_body), "2026-02-28");
    for _ in 0..2 {
        assert_eq!(
            send(&good).await.unwrap().json::<Value>().await.unwrap(),
            json!({"queued": 1, "skipped": 0})
        );
    }
    let mut conflicting = good.clone();
    conflicting["metadata"][&id]["diary_date"] = json!("2026-03-01");
    assert_eq!(send(&conflicting).await.unwrap().status(), 409);

    let db = state.lock().unwrap();
    let row = store::recording(&db, &id).unwrap().unwrap();
    assert_eq!(row["diary_type"], "thought");
    assert_eq!(row["diary_date"], "2026-02-28");
    server.abort();
}
