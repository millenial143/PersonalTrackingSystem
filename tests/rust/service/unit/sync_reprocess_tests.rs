use super::*;
use crate::sync::assets::http_tests::peer;

#[test]
fn status_checks_binding_and_returns_only_diary_status() {
    let server_id = Uuid::new_v4();
    let recording_id = Uuid::new_v4();
    let route: &'static str = Box::leak(format!("/v1/recordings/{recording_id}").into_boxed_str());
    let mut settings = Settings {
        server_id: Some(server_id),
        token: "test".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    let params = json!({"server_id":server_id, "recording_id":recording_id});
    for kind in ["task", "diary"] {
        let (origin, handle) = peer(vec![
            ("GET", "/v1/info", 200, serde_json::to_vec(&json!({"server_id":server_id})).unwrap()),
            ("GET", route, 200, serde_json::to_vec(&json!({"recording":{
                "id":recording_id, "kind":kind, "state":"ready", "error":null, "transcript":"private"
            }})).unwrap()),
        ]);
        settings.origin = origin;
        let response = read_or_retry(&settings, false, &params);
        if kind == "diary" {
            assert_eq!(
                response.unwrap(),
                json!({"recording":{"id":recording_id,"state":"ready","error":null}})
            );
        } else {
            assert!(response.is_err());
        }
        assert_eq!(handle.join().unwrap().len(), 2);
    }
    let (origin, handle) = peer(vec![(
        "GET",
        "/v1/info",
        200,
        serde_json::to_vec(&json!({"server_id":Uuid::new_v4()})).unwrap(),
    )]);
    settings.origin = origin;
    assert!(read_or_retry(&settings, false, &params).is_err());
    assert_eq!(handle.join().unwrap().len(), 1);
    let retry_route: &'static str = Box::leak(format!("{route}/retry").into_boxed_str());
    let request_id = Uuid::new_v4();
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/info",
            200,
            serde_json::to_vec(&json!({"server_id":server_id})).unwrap(),
        ),
        (
            "GET",
            route,
            200,
            serde_json::to_vec(&json!({"recording":{
                "id":recording_id, "kind":"diary", "state":"failed"
            }}))
            .unwrap(),
        ),
        (
            "POST",
            retry_route,
            200,
            serde_json::to_vec(&json!({"recording":{
                "id":recording_id, "kind":"diary", "state":"transcribed"
            }}))
            .unwrap(),
        ),
    ]);
    settings.origin = origin;
    let params =
        json!({"server_id":server_id, "recording_id":recording_id, "request_id":request_id});
    assert_eq!(
        read_or_retry(&settings, true, &params).unwrap()["recording"]["state"],
        "transcribed"
    );
    let requests = handle.join().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[2].1).unwrap(),
        json!({"request_id":request_id})
    );
}

fn meta(id: Uuid, revision: u64, bytes: &[u8]) -> Value {
    json!({"id":id,"path":"Notes/note.md","revision":revision,"sha256":pts_storage::hash(bytes),"size":bytes.len(),"kind":"markdown","recording_id":null,"deleted":false,"updated_at":"2026-12-18T00:00:00Z"})
}

#[test]
fn uploads_exact_local_markdown_before_repeat_and_conflict_prevents_repeat() {
    for conflict_case in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let diary = tempfile::tempdir().unwrap();
        fs::create_dir(diary.path().join("Notes")).unwrap();
        let edited = b"# User edited whole note\n\nKeep this text exactly.\n";
        fs::write(diary.path().join("Notes/note.md"), edited).unwrap();
        let asset_id = Uuid::new_v4();
        let recording_id = Uuid::new_v4();
        let mut s = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: diary.path().to_str().unwrap().into(),
            token: "test".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        let old = meta(asset_id, 1, b"old content");
        let manifest = json!({"entries":{asset_id.to_string():{"remote":old,"path":"Notes/note.md","hash":pts_storage::hash(b"old content")}},"pending":{},"conflicts":{}});
        let key =
            pts_storage::hash(format!("{}:{}", s.server_id.unwrap(), s.diary_folder).as_bytes());
        write_json(
            &root.path().join(format!("sync-assets-{key}.json")),
            &manifest,
        )
        .unwrap();
        let mut script = vec![
            (
                "GET",
                "/v1/info",
                200,
                serde_json::to_vec(
                    &json!({"capabilities":{"diary_assets":true,"diary_reprocess":true}}),
                )
                .unwrap(),
            ),
            (
                "GET",
                "/v1/diary/assets",
                200,
                serde_json::to_vec(&json!({"files":[old]})).unwrap(),
            ),
        ];
        if conflict_case {
            script.push((
                "PUT",
                "/v1/diary/assets/",
                409,
                serde_json::to_vec(&json!({"current":meta(asset_id,2,b"remote edit")})).unwrap(),
            ));
            script.push(("GET", "/v1/diary/assets/", 200, b"remote edit".to_vec()));
        } else {
            script.push((
                "PUT",
                "/v1/diary/assets/",
                200,
                serde_json::to_vec(&json!({"file":meta(asset_id,2,edited)})).unwrap(),
            ));
            let route =
                Box::leak(format!("/v1/recordings/{recording_id}/reprocess").into_boxed_str());
            script.push((
                "POST",
                route,
                200,
                serde_json::to_vec(&json!({"recording":{"id":recording_id,"state":"transcribed"}}))
                    .unwrap(),
            ));
        }
        let (origin, handle) = peer(script);
        s.origin = origin;
        let result = run(
            root.path(),
            &s,
            &Remote::new(s.clone()).unwrap(),
            &json!({"recording_id":recording_id,"request_id":Uuid::new_v4()}),
        );
        let sent = handle.join().unwrap();
        assert_eq!(sent[2].1, edited);
        if conflict_case {
            assert!(result.is_err());
            assert!(!sent.iter().any(|(route, _)| route.starts_with("POST")));
            assert!(!path(root.path(), &s).unwrap().exists());
        } else {
            result.unwrap();
            assert!(sent[3].0.starts_with("POST"));
        }
        assert_eq!(
            fs::read(diary.path().join("Notes/note.md")).unwrap(),
            edited
        );
    }
}

#[test]
fn invalid_ids_and_unconfirmed_changes_block_before_post() {
    assert!(parse_id(&json!({"recording_id":"../bad"}), "recording_id").is_err());
    assert!(synced(&json!({"conflicts":1,"deletions":[]})).is_err());
    assert!(synced(&json!({"conflicts":0,"deletions":[{"id":"deleted"}]})).is_err());
    assert!(synced(&json!({"conflicts":0,"deletions":[]})).is_ok());
}

#[test]
fn lost_ack_replays_durable_request_without_resync_even_after_ui_reopens() {
    let root = tempfile::tempdir().unwrap();
    let recording_id = Uuid::new_v4();
    let original_id = Uuid::new_v4();
    let mut settings = Settings {
        server_id: Some(Uuid::new_v4()),
        token: "test".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    write_json(
        &path(root.path(), &settings).unwrap(),
        &Pending {
            recording_id,
            request_id: original_id,
        },
    )
    .unwrap();
    let route: &'static str =
        Box::leak(format!("/v1/recordings/{recording_id}/reprocess").into_boxed_str());
    let params = json!({"recording_id":recording_id,"request_id":Uuid::new_v4()});
    let (origin, handle) = peer(vec![("POST", route, 0, vec![])]);
    settings.origin = origin;
    assert!(
        run(
            root.path(),
            &settings,
            &Remote::new(settings.clone()).unwrap(),
            &params
        )
        .is_err()
    );
    let lost = handle.join().unwrap();
    let (origin, handle) = peer(vec![(
        "POST",
        route,
        200,
        serde_json::to_vec(&json!({"recording":{"id":recording_id,"state":"transcribed"}}))
            .unwrap(),
    )]);
    settings.origin = origin;
    run(
        root.path(),
        &settings,
        &Remote::new(settings.clone()).unwrap(),
        &params,
    )
    .unwrap();
    let replay = handle.join().unwrap();
    assert_eq!(lost[0].1, replay[0].1);
    assert_eq!(
        serde_json::from_slice::<Value>(&replay[0].1).unwrap()["request_id"],
        json!(original_id)
    );
    assert!(!path(root.path(), &settings).unwrap().exists());
}
