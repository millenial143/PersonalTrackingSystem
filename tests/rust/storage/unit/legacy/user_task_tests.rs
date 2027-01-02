use super::*;

#[test]
fn user_marker_validation_and_stale_extension_update_preserve_data() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path()).unwrap();
    let project = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    let created = store
        .request(
            "tasks.create",
            json!({
                "project_id": project, "request_id": Uuid::new_v4(), "title": "Review by user"
            }),
        )
        .unwrap();
    assert!(
        created["task"]["extensions"]
            .get("pts.requires_user")
            .is_none()
    );
    let task = created["task"]["id"].clone();
    let update = |etag: &Value, extensions: Value| {
        store.request(
            "tasks.update",
            json!({
                "project_id": project, "task_id": task, "request_id": Uuid::new_v4(),
                "expected_etag": etag, "patch": {"extensions": extensions}
            }),
        )
    };
    let changed = update(
        &created["etag"],
        json!({"foreign": {"keep": [1,2]}, "pts.requires_user": true}),
    )
    .unwrap();
    let stale = update(&created["etag"], json!({"pts.requires_user": false})).unwrap_err();
    assert_eq!(json!(stale.code), "CONFLICT");
    for bad in [Value::Null, json!("true"), json!(1), json!({}), json!([])] {
        let error = update(&changed["etag"], json!({"pts.requires_user": bad})).unwrap_err();
        assert_eq!(json!(error.code), "VALIDATION_ERROR");
        assert!(
            error
                .field_errors
                .contains_key("extensions.pts.requires_user")
        );
    }
    let current = store
        .request("tasks.get", json!({"project_id":project,"task_id":task}))
        .unwrap();
    assert_eq!(current["task"], changed["task"]);
    assert_eq!(current["etag"], changed["etag"]);
    let invalid_create = store
        .request(
            "tasks.create",
            json!({
                "project_id": project, "request_id": Uuid::new_v4(), "title": "Invalid marker",
                "extensions": {"pts.requires_user":"false"}
            }),
        )
        .unwrap_err();
    assert_eq!(json!(invalid_create.code), "VALIDATION_ERROR");
    let cleared = update(
        &current["etag"],
        json!({"foreign": {"keep":[1,2]},"pts.requires_user":false}),
    )
    .unwrap();
    assert_eq!(cleared["task"]["status"], "todo");
    assert_eq!(cleared["task"]["extensions"]["pts.requires_user"], false);
    assert_eq!(
        cleared["task"]["extensions"]["foreign"],
        json!({"keep":[1,2]})
    );
}
