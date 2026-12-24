use pts_sync_server::{State, store};
use serde_json::{Value, json};
use uuid::Uuid;

const CREATED: &str = "2026-01-01T12:00:00Z";

fn task(project: Uuid, id: Uuid, parent: Option<Uuid>, title: &str) -> Value {
    let create = serde_json::from_value(json!({
        "request_id": Uuid::new_v4(),
        "project_id": project,
        "parent_task_id": parent,
        "title": title
    }))
    .unwrap();
    serde_json::to_value(pts_domain::Task::from_create(create, id).unwrap()).unwrap()
}

fn task_change(project: Uuid, id: Uuid, revision: u64, value: Value) -> store::Change {
    store::Change {
        kind: "task".into(),
        id: format!("{project}/{id}"),
        base_revision: revision,
        value,
    }
}

#[test]
fn concurrent_parent_changes_return_a_receipted_dependency_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let mut conn = state.lock().unwrap();
    let [database, project, x, y] = [(); 4].map(|()| Uuid::new_v4());
    let request = |changes| store::SyncRequest {
        request_id: Uuid::new_v4(),
        database_id: database,
        personal_project_id: project,
        changes,
        recurrence_bases: Default::default(),
    };
    let x_from = task(project, x, None, "X");
    let y_from = task(project, y, None, "Y");
    store::sync(
        &mut conn,
        "A",
        request(vec![
            store::Change {
                kind: "project".into(),
                id: project.to_string(),
                base_revision: 0,
                value: json!({
                    "project": {
                        "schema_version": 1, "id": project, "name": "Synthetic",
                        "description": "", "created_at": CREATED, "updated_at": CREATED,
                        "archived_at": null, "revision": 1
                    },
                    "parent_project_id": null
                }),
            },
            task_change(project, x, 0, x_from.clone()),
            task_change(project, y, 0, y_from.clone()),
        ]),
        true,
    )
    .unwrap();
    let x_id = format!("{project}/{x}");
    let y_id = format!("{project}/{y}");
    let current_x = store::record(&conn, "task", &x_id).unwrap().unwrap();
    let y_base = store::record(&conn, "task", &y_id)
        .unwrap()
        .unwrap()
        .revision;

    let mut x_to = x_from;
    x_to["parent_task_id"] = json!(y);
    let mut y_to = y_from;
    y_to["parent_task_id"] = json!(x);
    let request_a = request(vec![task_change(
        project,
        x,
        current_x.revision,
        x_to.clone(),
    )]);
    let request_b = request(vec![task_change(project, y, y_base, y_to)]);
    store::sync(&mut conn, "B", request_b, true).unwrap();
    let prior = store::snapshot(&conn).unwrap();

    let response = store::sync(&mut conn, "A", request_a.clone(), true).unwrap();
    assert_eq!(response["applied"], json!([]));
    assert_eq!(response["revision"], prior["revision"]);
    assert_eq!(response["records"], prior["records"]);
    let conflicts = response["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["kind"], "task");
    assert_eq!(conflicts[0]["id"], x_id);
    assert_eq!(conflicts[0]["incoming"], x_to);
    assert_eq!(conflicts[0]["current"], json!(current_x));
    assert_eq!(store::snapshot(&conn).unwrap(), prior);

    let z = Uuid::new_v4();
    store::sync(
        &mut conn,
        "B",
        request(vec![task_change(
            project,
            z,
            0,
            task(project, z, None, "Z"),
        )]),
        true,
    )
    .unwrap();
    assert_eq!(
        store::sync(&mut conn, "A", request_a, true).unwrap(),
        response
    );
}
