use pts_sync_server::{Shared, State, api, diary, store};
use reqwest::{Client, Response, StatusCode};
use serde_json::Value;
use tempfile::tempdir;
use uuid::Uuid;

struct DiaryApi {
    client: Client,
    base: String,
    key: String,
    server: tokio::task::JoinHandle<()>,
}

impl DiaryApi {
    async fn start(state: &Shared) -> Self {
        let (_, key) = store::issue_key(&state.lock().unwrap(), "test", "desktop").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1/diary/assets", listener.local_addr().unwrap());
        let router = api::router(state.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            client: Client::builder().no_proxy().build().unwrap(),
            base,
            key,
            server,
        }
    }

    async fn put(
        &self,
        id: Uuid,
        request_id: Uuid,
        path: &str,
        revision: u64,
        body: &'static str,
    ) -> Response {
        self.client
            .put(format!("{}/{id}", self.base))
            .bearer_auth(&self.key)
            .query(&[
                ("request_id", request_id.to_string()),
                ("base_revision", revision.to_string()),
                ("path", path.into()),
            ])
            .body(body)
            .send()
            .await
            .unwrap()
    }

    async fn get(&self, suffix: &str) -> Response {
        self.client
            .get(format!("{}{suffix}", self.base))
            .bearer_auth(&self.key)
            .send()
            .await
            .unwrap()
    }
}

impl Drop for DiaryApi {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[tokio::test]
async fn both_prefix_directions_fail_before_committing() {
    for (first, second) in [("sample/note.md", "sample"), ("sample", "sample/note.md")] {
        let dir = tempdir().unwrap();
        let state = State::open(dir.path().into(), None).unwrap();
        let api = DiaryApi::start(&state).await;
        let existing_id = Uuid::new_v4();
        let rejected_id = Uuid::new_v4();
        let request_id = Uuid::new_v4();
        let existing = api
            .put(existing_id, Uuid::new_v4(), first, 0, "existing bytes")
            .await
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let rejected = api
            .put(rejected_id, request_id, second, 0, "other bytes")
            .await;
        assert_eq!(
            rejected.status(),
            StatusCode::CONFLICT,
            "{first} -> {second}"
        );
        let error = rejected.json::<Value>().await.unwrap();
        assert_eq!(error["error"]["code"], "PATH_CONFLICT");
        assert_eq!(error["current"], existing["file"]);
        {
            let db = state.lock().unwrap();
            for table in [
                "diary_assets",
                "diary_asset_versions",
                "diary_asset_projection",
            ] {
                let count: i64 = db
                    .query_row(
                        &format!("SELECT count(*) FROM {table} WHERE id=?1"),
                        [rejected_id.to_string()],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(count, 0, "{table}");
            }
            let count: i64 = db
                .query_row(
                    "SELECT count(*) FROM receipts WHERE request_id=?1",
                    [request_id.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0);
        }
        assert_eq!(api.get("").await.status(), StatusCode::OK);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("diary").join(first)).unwrap(),
            "existing bytes"
        );
    }
}

#[tokio::test]
async fn old_conflicting_assets_can_be_read_and_renamed_after_restart() {
    let dir = tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let child = Uuid::new_v4();
    let parent = Uuid::new_v4();
    {
        let db = state.lock().unwrap();
        for (id, path, text) in [
            (child, "sample/note.md", "child bytes"),
            (parent, "sample", "parent bytes"),
        ] {
            let id = id.to_string();
            let sha = diary::store_blob(&state, text.as_bytes()).unwrap();
            db.execute(
                "INSERT INTO diary_assets VALUES(?1,?2,1,?3,?4,'text',NULL,0,?5)",
                rusqlite::params![id, path, sha, text.len() as i64, pts_sync_server::now()],
            )
            .unwrap();
            let metadata = diary::asset(&db, &id).unwrap().unwrap().to_string();
            db.execute(
                "INSERT INTO diary_asset_versions VALUES(?1,1,?2)",
                rusqlite::params![id, metadata],
            )
            .unwrap();
            db.execute("INSERT INTO diary_asset_projection VALUES(?1)", [&id])
                .unwrap();
        }
    }
    let diary_root = dir.path().join("diary");
    std::fs::create_dir(diary_root.join("sample")).unwrap();
    std::fs::write(diary_root.join("sample/note.md"), "child bytes").unwrap();
    drop(state);

    let state = State::open(dir.path().into(), None).unwrap();
    let api = DiaryApi::start(&state).await;
    let manifest = api
        .get("")
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let blocked = manifest["projection_conflicts"].as_array().unwrap();
    assert_eq!(blocked.len(), 2);
    for (id, bytes) in [(child, "child bytes"), (parent, "parent bytes")] {
        assert!(blocked.contains(&Value::String(id.to_string())));
        let response = api.get(&format!("/{id}")).await.error_for_status().unwrap();
        assert_eq!(response.text().await.unwrap(), bytes);
    }

    let stale = api
        .put(parent, Uuid::new_v4(), "renamed", 0, "parent bytes")
        .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    assert_eq!(
        api.put(parent, Uuid::new_v4(), "renamed", 1, "parent bytes")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        std::fs::read_to_string(diary_root.join("sample/note.md")).unwrap(),
        "child bytes"
    );
    assert_eq!(
        std::fs::read_to_string(diary_root.join("renamed")).unwrap(),
        "parent bytes"
    );
    let db = state.lock().unwrap();
    let pending: i64 = db
        .query_row("SELECT count(*) FROM diary_asset_projection", [], |row| {
            row.get(0)
        })
        .unwrap();
    let versions: i64 = db
        .query_row(
            "SELECT count(*) FROM diary_asset_versions WHERE id=?1",
            [parent.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 0);
    assert_eq!(versions, 2);
}

#[test]
fn component_boundaries_tombstones_and_generated_sources_share_admission() {
    let dir = tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let sha = diary::store_blob(&state, b"fixture").unwrap();
    let recording = Uuid::new_v4().to_string();
    let audio_path = format!("Recordings/{recording}.mp3");
    let id = Uuid::new_v4().to_string();
    let db = state.lock().unwrap();
    let put = |id: &str, path: &str, deleted: bool| {
        diary::put_asset(&state, &db, id, path, &sha, 7, "text", None, deleted)
    };
    put(&id, "foo%_/note", false).unwrap();
    for path in ["foo%_x", "fooAB", "foo%_/sibling"] {
        put(&Uuid::new_v4().to_string(), path, false).unwrap();
    }
    let rejected = put(&Uuid::new_v4().to_string(), "foo%_", false).unwrap_err();
    assert_eq!(rejected.code, "PATH_CONFLICT");
    put(&id, "foo%_/note", true).unwrap();
    put(&Uuid::new_v4().to_string(), "foo%_/note/child", false).unwrap();
    let rejected = put(&Uuid::new_v4().to_string(), "foo%_/note", false).unwrap_err();
    assert_eq!(rejected.current.unwrap()["id"], id);
    let source_blocker = Uuid::new_v4().to_string();
    put(&source_blocker, "Recordings", false).unwrap();
    let rejected =
        diary::source_in_tx(&state, &db, &recording, "Recordings", "mp3", b"audio").unwrap_err();
    assert_eq!(rejected.code, "PATH_CONFLICT");
    assert_eq!(rejected.current.unwrap()["id"], source_blocker);
    put(&source_blocker, &audio_path, false).unwrap();
    let rejected =
        diary::source_in_tx(&state, &db, &recording, "Recordings", "mp3", b"audio").unwrap_err();
    assert_eq!(rejected.code, "PATH_CONFLICT");
    assert_eq!(rejected.current.unwrap()["id"], source_blocker);
}

#[tokio::test]
async fn old_legacy_flat_name_and_uuid_alias_conflicts_leave_all_bytes_accessible() {
    let dir = tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let api = DiaryApi::start(&state).await;
    let legacy = Uuid::new_v4();
    let alias = format!("{legacy}.md");
    for path in [alias.as_str(), "original.md/note"] {
        assert_eq!(
            api.put(Uuid::new_v4(), Uuid::new_v4(), path, 0, "arbitrary asset")
                .await
                .status(),
            StatusCode::OK
        );
    }
    let original = format!("---\npts_file_id: {legacy}\n---\n\nlegacy note");
    state
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO diary_files VALUES(?1,?2,'processed','original.md',1,?3,0,?4)",
            rusqlite::params![
                legacy.to_string(),
                Uuid::new_v4().to_string(),
                original,
                pts_sync_server::now()
            ],
        )
        .unwrap();
    drop(api);
    drop(state);

    let state = State::open(dir.path().into(), None).unwrap();
    let _guard = store::serve_lock(&state).unwrap();
    let api = DiaryApi::start(&state).await;
    assert_eq!(api.get("").await.status(), StatusCode::OK);
    let url = format!("{}/files/{legacy}", api.base.trim_end_matches("/assets"));
    let response: Value = api
        .client
        .get(&url)
        .bearer_auth(&api.key)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["text"], original);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("diary").join(&alias)).unwrap(),
        "arbitrary asset"
    );
    let update = api
        .client
        .put(&url)
        .bearer_auth(&api.key)
        .json(&serde_json::json!({
            "request_id": Uuid::new_v4(), "base_revision": 1, "name": "recovered.md",
            "text": original, "deleted": false,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(update.status(), StatusCode::OK);
    let response = api
        .get(&format!("/{legacy}"))
        .await
        .error_for_status()
        .unwrap();
    assert_eq!(response.text().await.unwrap(), original);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("diary").join(alias)).unwrap(),
        "arbitrary asset"
    );
}

#[tokio::test]
async fn deleted_and_unbridged_legacy_mirrors_do_not_obstruct_new_assets() {
    for deleted in [true, false] {
        let dir = tempdir().unwrap();
        let state = State::open(dir.path().into(), None).unwrap();
        let api = DiaryApi::start(&state).await;
        if !deleted {
            assert_eq!(
                api.put(
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                    "flat.md/child",
                    0,
                    "blocking asset"
                )
                .await
                .status(),
                StatusCode::OK
            );
        }
        let legacy = Uuid::new_v4();
        let text = format!("---\npts_file_id: {legacy}\n---\n\nlegacy note");
        state
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO diary_files VALUES(?1,?2,'processed','flat.md',1,?3,0,?4)",
                rusqlite::params![
                    legacy.to_string(),
                    Uuid::new_v4().to_string(),
                    text,
                    pts_sync_server::now()
                ],
            )
            .unwrap();
        let text_url = format!("{}/files/{legacy}", api.base.trim_end_matches("/assets"));
        let alias = dir.path().join("diary").join(format!("{legacy}.md"));
        if deleted {
            assert_eq!(api.get("").await.status(), StatusCode::OK);
        } else {
            std::fs::write(&alias, &text).unwrap();
        }
        let response = api
            .client
            .get(&text_url)
            .bearer_auth(&api.key)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(response["text"], text);
        assert_eq!(std::fs::read_to_string(&alias).unwrap(), text);
        if deleted {
            let response = api
                .client
                .put(&text_url)
                .bearer_auth(&api.key)
                .json(&serde_json::json!({
                    "request_id": Uuid::new_v4(), "base_revision": 1, "name": "flat.md",
                    "text": null, "deleted": true,
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
        let id = Uuid::new_v4();
        let response = api
            .put(
                id,
                Uuid::new_v4(),
                &format!("{legacy}.md/note"),
                0,
                "new bytes",
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK, "deleted={deleted}");
        assert_eq!(api.get("").await.status(), StatusCode::OK);
        drop(api);
        drop(state);
        let reopened = State::open(dir.path().into(), None).unwrap();
        let _guard = store::serve_lock(&reopened).unwrap();
        assert_eq!(
            std::fs::read_to_string(alias.join("note")).unwrap(),
            "new bytes"
        );
        let db = reopened.lock().unwrap();
        assert_eq!(
            store::diary_file(&db, &legacy.to_string())
                .unwrap()
                .unwrap()["file"]["deleted"],
            deleted
        );
        assert_eq!(
            db.query_row(
                "SELECT text FROM diary_files WHERE id=?1",
                [legacy.to_string()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            text
        );
    }
}

async fn unrecorded_alias_rejects_competing_upload(nested: bool) {
    let dir = tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let id = Uuid::new_v4();
    let recorded = format!("---\npts_file_id: {id}\n---\nrecorded");
    let edited = format!("---\npts_file_id: {id}\n---\nexternal edit");
    state
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO diary_files VALUES(?1,?2,'processed','flat.md',1,?3,1,?4)",
            rusqlite::params![
                id.to_string(),
                Uuid::new_v4().to_string(),
                recorded,
                pts_sync_server::now()
            ],
        )
        .unwrap();
    let api = DiaryApi::start(&state).await;
    assert_eq!(api.get("").await.status(), StatusCode::OK);
    let alias_name = format!("{id}.md");
    let alias = dir.path().join("diary").join(&alias_name);
    std::fs::write(&alias, &edited).unwrap();
    diary::reconcile(&state).unwrap();
    let path = if nested {
        format!("{alias_name}/note")
    } else {
        alias_name
    };
    let other = Uuid::new_v4();
    let response = api.put(other, Uuid::new_v4(), &path, 0, "new bytes").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = response.json::<Value>().await.unwrap();
    assert_eq!(body["error"]["code"], "PATH_CONFLICT");
    assert_eq!(body["current"]["id"], id.to_string());
    assert!(
        diary::asset(&state.lock().unwrap(), &other.to_string())
            .unwrap()
            .is_none()
    );
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), edited);
    assert_eq!(api.get("").await.status(), StatusCode::OK);
    drop(api);
    drop(state);
    let reopened = State::open(dir.path().into(), None).unwrap();
    let _guard = store::serve_lock(&reopened).unwrap();
    let api = DiaryApi::start(&reopened).await;
    assert_eq!(api.get("").await.status(), StatusCode::OK);
    assert_eq!(std::fs::read_to_string(alias).unwrap(), edited);
}

#[tokio::test]
async fn unrecorded_alias_rejects_exact_upload() {
    unrecorded_alias_rejects_competing_upload(false).await;
}

#[tokio::test]
async fn unrecorded_alias_rejects_nested_upload() {
    unrecorded_alias_rejects_competing_upload(true).await;
}

#[tokio::test]
async fn old_projection_obstructed_by_unrecorded_alias_can_be_renamed() {
    for nested in [false, true] {
        let dir = tempdir().unwrap();
        let state = State::open(dir.path().into(), None).unwrap();
        let legacy = Uuid::new_v4();
        let active = Uuid::new_v4();
        let alias = format!("{legacy}.md");
        let path = if nested {
            format!("{alias}/note")
        } else {
            alias.clone()
        };
        let edited = format!("---\npts_file_id: {legacy}\n---\nexternal edit");
        {
            let db = state.lock().unwrap();
            db.execute(
                "INSERT INTO diary_files VALUES(?1,?2,'processed','flat.md',1,'recorded',1,?3)",
                rusqlite::params![
                    legacy.to_string(),
                    Uuid::new_v4().to_string(),
                    pts_sync_server::now()
                ],
            )
            .unwrap();
            let sha = diary::store_blob(&state, b"saved asset").unwrap();
            diary::put_asset(
                &state,
                &db,
                &active.to_string(),
                &path,
                &sha,
                11,
                "text",
                None,
                false,
            )
            .unwrap();
        }
        let target = dir.path().join("diary").join(alias);
        std::fs::write(&target, &edited).unwrap();
        drop(state);
        let reopened = State::open(dir.path().into(), None).unwrap();
        let _guard = store::serve_lock(&reopened).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), edited);
        let api = DiaryApi::start(&reopened).await;
        let manifest = api
            .get("")
            .await
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(
            manifest["projection_conflicts"],
            serde_json::json!([active])
        );
        assert_eq!(
            api.get(&format!("/{active}"))
                .await
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap(),
            "saved asset"
        );
        assert_eq!(
            api.put(active, Uuid::new_v4(), "restored", 1, "saved asset")
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(std::fs::read_to_string(target).unwrap(), edited);
        let manifest = api
            .get("")
            .await
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(manifest["projection_conflicts"], serde_json::json!([]));
    }
}
