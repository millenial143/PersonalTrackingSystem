use super::*;

#[test]
fn changing_timezone_keeps_the_next_plan_after_each_retained_occurrence() {
    let dir = tempfile::tempdir().unwrap();
    let api = Store::new(dir.path()).unwrap();
    let project: Uuid =
        decode(api.request("projects.list", json!({})).unwrap()["personal_project_id"].clone())
            .unwrap();
    let (conn, _) = database::selected(dir.path()).unwrap();
    let store = SqlStore { conn: &conn };
    let mut task = Task::from_create(
        decode(json!({
            "project_id": project,
            "title": "Повтор",
            "request_id": Uuid::new_v4(),
            "extensions": {
                (RECURRENCE_KEY): {
                    "kind": "interval", "every_days": 1, "start_on": "2024-01-03", "timezone": "UTC"
                },
                "custom": {"retained": true}
            }
        }))
        .unwrap(),
        Uuid::new_v4(),
    )
    .unwrap();
    let instant = |value| {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    };
    let done = || decode(json!({"status": "done"})).unwrap();
    let first = store
        .apply_task_patch(&mut task, done(), instant("2024-01-03T00:01:00Z"))
        .unwrap()
        .unwrap();
    assert_eq!(first.planned_on.as_deref(), Some("2024-01-03"));

    let mut earlier_plan = task.clone();
    earlier_plan.planned_on = Some("2024-01-02".into());
    let latest_completion = earlier_plan
        .recurrence_occurrence(Uuid::new_v4(), "2024-01-03T00:01:30.000Z")
        .unwrap();
    let history = [first, latest_completion].map(|run| store.save_task(run).unwrap());

    let mut extensions = task.extensions.clone();
    extensions[RECURRENCE_KEY]["timezone"] = json!("America/Los_Angeles");
    let edit = decode(json!({"extensions": extensions})).unwrap();
    assert!(
        store
            .apply_task_patch(&mut task, edit, instant("2024-01-03T00:02:00Z"))
            .unwrap()
            .is_none()
    );
    assert_eq!(task.planned_on.as_deref(), Some("2024-01-04"));

    let next = store
        .apply_task_patch(&mut task, done(), instant("2024-01-04T08:01:00Z"))
        .unwrap()
        .unwrap();
    assert_eq!(next.planned_on.as_deref(), Some("2024-01-04"));
    assert_eq!(task.planned_on.as_deref(), Some("2024-01-05"));
    for saved in history {
        let id = decode(saved["task"]["id"].clone()).unwrap();
        let retained = store.task(project, id).unwrap();
        assert_eq!(json!(retained.task), saved["task"]);
    }
}

#[test]
fn recurring_completions_use_local_calendar_and_keep_each_snapshot() {
    let conn = Connection::open_in_memory().unwrap();
    let store = SqlStore { conn: &conn };
    let mut task = Task::from_create(
        decode(json!({
            "project_id":Uuid::new_v4(),"title":"Повтор","request_id":Uuid::new_v4(),
            "extensions":{"pts.recurrence":{"kind":"interval","every_days":1,"start_on":"2024-02-28","timezone":"Asia/Yekaterinburg"}}
        })).unwrap(),
        Uuid::new_v4(),
    ).unwrap();
    let patch = || decode(json!({"status":"done"})).unwrap();
    let instant = |value| {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    };
    let first = store
        .apply_task_patch(&mut task, patch(), instant("2024-02-29T20:00:00Z"))
        .unwrap()
        .unwrap();
    assert_eq!(first.planned_on.as_deref(), Some("2024-02-28"));
    assert_eq!(
        first.completed_at.as_deref(),
        Some("2024-02-29T20:00:00.000Z")
    );
    assert_eq!(task.planned_on.as_deref(), Some("2024-03-02"));
    let second = store
        .apply_task_patch(&mut task, patch(), instant("2024-03-01T20:00:00Z"))
        .unwrap()
        .unwrap();
    assert_eq!(second.planned_on.as_deref(), Some("2024-03-02"));
    assert_eq!(task.planned_on.as_deref(), Some("2024-03-03"));
    assert_ne!(first.id, second.id);
    for snapshot in [first, second] {
        snapshot.validate().unwrap();
        assert_eq!(
            snapshot.extensions[RECURRENCE_OCCURRENCE_KEY]["series_id"],
            json!(task.id)
        );
    }
}
