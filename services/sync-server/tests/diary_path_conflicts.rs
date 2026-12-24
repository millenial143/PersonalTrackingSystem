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
