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

fn personal_project(project: Uuid) -> store::Change {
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
        accepted_move_seq: None,
        move_v1: None,
        requires_instruction_modules: None,
    };
    let x_from = task(project, x, None, "X");
    let y_from = task(project, y, None, "Y");
    store::sync(
        &mut conn,
        "A",
        request(vec![
            personal_project(project),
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
    let request_a = request(vec![task_change(project, x, current_x.revision, x_to)]);
    let request_b = request(vec![task_change(project, y, y_base, y_to)]);
    store::sync(&mut conn, "B", request_b, true).unwrap();
    let prior = store::snapshot(&conn).unwrap();

    let response = store::sync(&mut conn, "A", request_a.clone(), true).unwrap();
    assert_eq!(response["applied"], json!([]));
    assert_eq!(response["revision"], prior["revision"]);
    assert_eq!(response["records"], prior["records"]);
    let conflicts = response["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(
        conflicts[0],
        json!({
            "kind":"task","id":x_id,"base_revision":current_x.revision,
            "reason":"dependent_records"
        })
    );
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

#[test]
fn invalid_first_upload_leaves_no_binding_or_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let mut conn = state.lock().unwrap();
    let [database, project, x, y] = [(); 4].map(|()| Uuid::new_v4());
    let mut request = store::SyncRequest {
        request_id: Uuid::new_v4(),
        database_id: database,
        personal_project_id: project,
        changes: vec![
            personal_project(project),
            task_change(project, x, 0, task(project, x, Some(y), "X")),
            task_change(project, y, 0, task(project, y, Some(x), "Y")),
        ],
        recurrence_bases: Default::default(),
        accepted_move_seq: None,
        move_v1: None,
        requires_instruction_modules: None,
    };
    let error = store::sync(&mut conn, "A", request.clone(), true).unwrap_err();
    assert_eq!(error.code, "INVALID_DATA");
    assert_eq!(error.message, "Task hierarchy cycle");
    assert_eq!(store::meta(&conn, "database_id").unwrap(), None);
    assert_eq!(store::meta(&conn, "personal_project_id").unwrap(), None);
    assert!(store::records(&conn).unwrap().is_empty());
    assert_eq!(store::revision(&conn).unwrap(), 0);

    request.changes.pop();
    request.changes[1].value["parent_task_id"] = Value::Null;
    let result = store::sync(&mut conn, "A", request, true).unwrap();
    assert_eq!(result["database_id"], json!(database));
    assert_eq!(result["revision"], 2);
}

#[test]
fn graph_rejection_returns_compact_hints_for_new_records_and_recurrence_families() {
    let dir = tempfile::tempdir().unwrap();
    let state = State::open(dir.path().into(), None).unwrap();
    let mut conn = state.lock().unwrap();
    let [database, project, parent, master, run, draft] = [(); 6].map(|()| Uuid::new_v4());
    let master_id = format!("{project}/{master}");
    let request = |changes, recurrence_bases| store::SyncRequest {
        request_id: Uuid::new_v4(),
        database_id: database,
        personal_project_id: project,
        changes,
        recurrence_bases,
        accepted_move_seq: None,
        move_v1: None,
        requires_instruction_modules: None,
    };
    let mut series = task(project, master, None, "Daily series");
    series["description"] = json!("s".repeat(65_536));
    series["planned_on"] = json!("2026-01-02");
    series["extensions"]["pts.recurrence"] =
        json!({"kind":"interval","every_days":1,"start_on":"2026-01-02","timezone":"UTC"});
    store::sync(
        &mut conn,
        "A",
        request(
            vec![
                personal_project(project),
                task_change(project, parent, 0, task(project, parent, None, "Parent")),
                task_change(project, master, 0, series.clone()),
            ],
            [(master_id.clone(), 0)].into(),
        ),
        true,
    )
    .unwrap();
    let surviving = store::record(&conn, "task", &master_id).unwrap().unwrap();
    let parent_revision = store::record(&conn, "task", &format!("{project}/{parent}"))
        .unwrap()
        .unwrap()
        .revision;
    store::sync(
        &mut conn,
        "B",
        request(
            vec![task_change(project, parent, parent_revision, Value::Null)],
            Default::default(),
        ),
        true,
    )
    .unwrap();
    let prior = store::snapshot(&conn).unwrap();

    let mut occurrence = task(project, run, None, "Completed daily occurrence");
    occurrence["status"] = json!("done");
    occurrence["planned_on"] = json!("2026-01-02");
    occurrence["created_at"] = json!("2026-01-02T12:00:00Z");
    occurrence["updated_at"] = occurrence["created_at"].clone();
    occurrence["completed_at"] = occurrence["created_at"].clone();
    occurrence["extensions"]["pts.recurrence_occurrence"] =
        json!({"series_id":master,"scheduled_on":"2026-01-02"});
    series["planned_on"] = json!("2026-01-03");
    let mut draft_value = task(project, draft, Some(parent), "Draft");
    draft_value["description"] = json!("d".repeat(65_536));
    let result = store::sync(
        &mut conn,
        "A",
        request(
            vec![
                task_change(project, master, surviving.revision, series),
                task_change(project, run, 0, occurrence),
                task_change(project, draft, 0, draft_value),
            ],
            [(master_id.clone(), surviving.revision)].into(),
        ),
        true,
    )
    .unwrap();
    assert_eq!(result["applied"], json!([]));
    assert_eq!(result["records"], prior["records"]);
    assert_eq!(result["revision"], prior["revision"]);
    assert_eq!(
        result["recurrence_conflicts"],
        json!([{"id":master_id,"reason":"dependent_records","revision":surviving.revision}])
    );
    let refused = result["conflicts"].as_array().unwrap();
    assert_eq!(refused.len(), 2);
    let draft_id = format!("{project}/{draft}");
    let draft_conflict = refused.iter().find(|row| row["id"] == draft_id).unwrap();
    assert_eq!(
        *draft_conflict,
        json!({"kind":"task","id":draft_id,"base_revision":0,"reason":"dependent_records"})
    );
    let family_hint = refused.iter().find(|row| row["id"] == master_id).unwrap();
    assert_eq!(
        *family_hint,
        json!({
            "kind":"task","id":master_id,"base_revision":surviving.revision,
            "reason":"dependent_records"
        })
    );
    assert_eq!(store::snapshot(&conn).unwrap(), prior);
    let overhead =
        serde_json::to_vec(&result).unwrap().len() - serde_json::to_vec(&prior).unwrap().len();
    assert!(overhead < 2048, "Conflict hints added {overhead} bytes");
}
