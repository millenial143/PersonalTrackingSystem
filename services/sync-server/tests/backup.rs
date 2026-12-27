use pts_sync_server::{State, api, hash, now, store};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::{fs, io::Cursor};
use uuid::Uuid;

#[tokio::test]
async fn backup_stream_restores_database_recordings_and_diary_history() {
    let source = tempfile::tempdir().unwrap();
    let state = State::open(source.path().into(), None).unwrap();
    let (_, desktop) = store::issue_key(&state.lock().unwrap(), "PC", "desktop").unwrap();
    let (_, mobile) = store::issue_key(&state.lock().unwrap(), "Phone", "mobile").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let original = state.clone();
    let server =
        tokio::spawn(async move { axum::serve(listener, api::router(original)).await.unwrap() });
    let client = Client::builder().no_proxy().build().unwrap();
    let backup = format!("{base}/v1/backup");
    assert_eq!(
        client.get(&backup).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(&backup)
            .bearer_auth(&mobile)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let id = Uuid::new_v4();
    let audio = vec![37u8; 63_021];
    let response = client
        .put(format!("{base}/v1/recordings/{id}?kind=diary"))
        .bearer_auth(&mobile)
        .header("Content-Type", "audio/mpeg")
        .header("X-Audio-Sha256", hash(&audio))
        .header("X-Created-At", now())
        .body(audio.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let diary_file = Uuid::new_v4();
    for (revision, bytes) in ["original note", "updated note"].into_iter().enumerate() {
        let response = client
            .put(format!("{base}/v1/diary/assets/{diary_file}"))
            .query(&[
                ("request_id", Uuid::new_v4().to_string()),
                ("base_revision", revision.to_string()),
                ("path", "Notes/example.md".into()),
            ])
            .bearer_auth(&desktop)
            .body(bytes)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let empty = Uuid::new_v4();
    let response = client
        .put(format!("{base}/v1/diary/assets/{empty}"))
        .query(&[
            ("request_id", Uuid::new_v4().to_string()),
            ("base_revision", "0".into()),
            ("path", "Texts/empty.txt".into()),
        ])
        .bearer_auth(&desktop)
        .body("")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let before = client
        .get(format!("{base}/v1/info"))
        .bearer_auth(&desktop)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(before["capabilities"]["server_backup"], true);
    let response = client
        .get(&backup)
        .bearer_auth(&desktop)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/x-tar");
    assert_eq!(response.headers()["cache-control"], "no-store");
    let length = response.content_length().unwrap();
    let bytes = response.bytes().await.unwrap();
    assert_eq!(length, bytes.len() as u64);
    assert!(bytes.ends_with(&[0u8; 1024]));
    let destination = tempfile::tempdir().unwrap();
    tar::Archive::new(Cursor::new(bytes))
        .unpack(destination.path())
        .unwrap();
    assert_eq!(
        fs::read(destination.path().join(format!("audio/{id}.mp3"))).unwrap(),
        audio
    );
    for content in [b"original note".as_slice(), b"updated note".as_slice()] {
        assert_eq!(
            fs::read(destination.path().join("asset_blobs").join(hash(content))).unwrap(),
            content
        );
    }
    let restored = State::open(destination.path().into(), None).unwrap();
    assert_eq!(
        fs::read(destination.path().join("diary/Notes/example.md")).unwrap(),
        b"updated note"
    );
    assert_eq!(
        fs::metadata(destination.path().join("diary/Texts/empty.txt"))
            .unwrap()
            .len(),
        0
    );
    let db = restored.lock().unwrap();
    assert_eq!(store::info(&db).unwrap()["server_id"], before["server_id"]);
    assert_eq!(store::authenticate(&db, &desktop).unwrap().1, "desktop");
    assert_eq!(
        store::recording(&db, &id.to_string()).unwrap().unwrap()["audio_bytes"],
        audio.len()
    );
    assert_eq!(
        fs::read_dir(source.path().join("uploads")).unwrap().count(),
        0
    );
    fs::write(
        source.path().join(format!("audio/{id}.mp3")),
        vec![0u8; audio.len()],
    )
    .unwrap();
    let corrupted = client
        .get(&backup)
        .bearer_auth(&desktop)
        .send()
        .await
        .unwrap();
    assert_eq!(corrupted.status(), StatusCode::OK);
    assert!(
        corrupted.bytes().await.is_err(),
        "same-size corruption must interrupt the download"
    );
    server.abort();
}
