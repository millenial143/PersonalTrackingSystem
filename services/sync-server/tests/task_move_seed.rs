use pts_sync_server::{State, store};
use serde_json::{Value, json};
use uuid::Uuid;

#[test]
fn move_seed_is_pristine_idempotent_and_protects_retired_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let mut conn = state.lock().unwrap();
    let database = Uuid::new_v4();
    let personal = pts_domain::Project::new("Личное".into());
    let task = Uuid::new_v4();
    let retired_id = format!("{}/{}", personal.id, task);
    let retired_key = format!("task:{retired_id}");
    let payload = json!({
        "request_id":Uuid::new_v4(), "database_id":database, "personal_project_id":personal.id,
        "accepted_move_seq":0,
        "changes":[{"kind":"project","id":personal.id,"base_revision":0,"value":{"project":personal}}],
        "move_v1":{"kind":"seed","id":Uuid::new_v4(),"retired":[retired_key]},
    });
    let send = |conn: &mut _, device: &str, body: &Value| {
        store::client_sync(
            conn,
            device,
            serde_json::from_value(body.clone()).unwrap(),
            store::ClientCapabilities {
                recurrence: true,
                task_move: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let accepted = send(&mut conn, "desktop", &payload);
    assert_eq!(accepted["move_result"]["status"], "applied");
    assert_eq!(accepted["move_seq"], 1);
    assert_eq!(accepted["retired_task_keys"], json!([retired_key]));
    assert_eq!(accepted["moves"][0]["members"], json!([]));
    assert!(accepted["moves"][0].get("from").is_none());
    assert_eq!(send(&mut conn, "desktop", &payload), accepted);
    let row = store::record(&conn, "task", &retired_id).unwrap().unwrap();
    assert!(row.deleted);
    assert!(row.revision > 0);
    assert!(store::client_snapshot(&mut conn, Default::default(), None).is_err());
    let restored = store::client_snapshot(
        &mut conn,
        store::ClientCapabilities {
            task_move: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(restored["moves"], json!([]));
    assert_eq!(restored["move_seq"], 1);
    assert_eq!(restored["retired_task_keys"], json!([retired_key]));

    let other = Uuid::new_v4();
    let create = serde_json::from_value(json!({
        "project_id":personal.id,"request_id":Uuid::new_v4(),"title":"Child at old address",
        "parent_task_id":task,
    }))
    .unwrap();
    let child = pts_domain::Task::from_create(create, other).unwrap();
    let attached = json!({
        "request_id":Uuid::new_v4(), "database_id":database, "personal_project_id":personal.id,
        "accepted_move_seq":1,
        "changes":[{"kind":"task","id":format!("{}/{other}",personal.id),"base_revision":0,"value":child}],
    });
    let rejection = send(&mut conn, "desktop", &attached);
    assert_eq!(rejection["conflicts"][0]["reason"], "retired_task_address");

    let mut seed_again = payload;
    seed_again["request_id"] = json!(Uuid::new_v4());
    seed_again["accepted_move_seq"] = json!(1);
    seed_again["move_v1"]["id"] = json!(Uuid::new_v4());
    seed_again["changes"][0]["base_revision"] = json!(
        store::record(&conn, "project", &personal.id.to_string())
            .unwrap()
            .unwrap()
            .revision
    );
    assert_eq!(
        send(&mut conn, "other desktop", &seed_again)["move_result"]["status"],
        "conflict"
    );
    assert_eq!(store::snapshot(&conn).unwrap(), restored);
}
