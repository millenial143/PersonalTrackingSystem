use super::*;
use crate::sync::assets::http_tests::peer;
fn config() -> Value {
    json!({"schema_version":2,"task_prompt":"task","diary_types":[{"id":"diary","name":"Дневник","enabled":true,"append_date":true,"correct_prompt":"correct {text}","themes_prompt":"themes {text}","title_prompt":"title {text}"}]})
}
#[test]
fn lost_ack_is_replayed_and_server_cas_conflict_requires_review() {
    let root = tempfile::tempdir().unwrap();
    let mut s = Settings {
        server_id: Some(Uuid::new_v4()),
        token: "test-key".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    write_json(
        &path(root.path(), &s).unwrap(),
        &Cache {
            current: Some(Envelope {
                etag: "one".into(),
                config: config(),
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let state = local(root.path(), &s, "processing.get", &json!({})).unwrap();
    let mut mine = config();
    mine["task_prompt"] = json!("my new task prompt");
    local(
        root.path(),
        &s,
        "processing.save",
        &json!({"server_id":s.server_id,"local_hash":state["local_hash"],"config":mine}),
    )
    .unwrap();
    let (origin, handle) = peer(vec![("PUT", "/v1/processing/config", 0, vec![])]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    assert!(synchronize(root.path(), &s, &remote).is_err());
    let lost = handle.join().unwrap();
    let envelope = json!({"etag":"two","config":config()});
    let (origin, handle) = peer(vec![(
        "PUT",
        "/v1/processing/config",
        409,
        serde_json::to_vec(&json!({"current":envelope})).unwrap(),
    )]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    let state = synchronize(root.path(), &s, &remote).unwrap();
    assert_eq!(state["conflict"], envelope);
    let retry = handle.join().unwrap();
    assert_eq!(lost[0].1, retry[0].1);
    assert_eq!(load(root.path(), &s).unwrap().pending.unwrap().config, mine);
    local(
        root.path(),
        &s,
        "processing.resolve",
        &json!({"server_id":s.server_id,"local_hash":state["local_hash"],"choice":"local"}),
    )
    .unwrap();
    let envelope = json!({"etag":"three","config":mine});
    let response = serde_json::to_vec(&envelope).unwrap();
    let (origin, handle) = peer(vec![
        ("PUT", "/v1/processing/config", 200, response.clone()),
        ("GET", "/v1/processing/config", 200, response),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    assert_eq!(
        synchronize(root.path(), &s, &remote).unwrap()["pending"],
        false
    );
    let sent = handle.join().unwrap();
    let payload: Value = serde_json::from_slice(&sent[0].1).unwrap();
    assert_eq!(payload["expected_etag"], "two");
    assert_eq!(payload["config"], mine);
    assert_ne!(
        payload["request_id"],
        serde_json::from_slice::<Value>(&lost[0].1).unwrap()["request_id"]
    );
}
