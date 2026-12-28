use super::*;

const EXTENSIONS_LIMIT: usize = 16 * 1024;
const TASK_LIMIT: usize = 256 * 1024;

fn fixture() -> (tempfile::TempDir, Store, Value) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    let project = store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    (dir, store, project)
}

fn series_parameters(project: &Value) -> Value {
    json!({
        "project_id": project,
        "request_id": Uuid::new_v4(),
        "title": "Повтор",
        "description": "Описание",
        "outcome": "Итог выполненного повтора",
        "extensions": {
            (RECURRENCE_KEY): {
                "kind": "interval",
                "every_days": 1,
                "start_on": "2024-01-01",
                "timezone": "UTC"
            }
        }
    })
}

fn complete(store: &Store, series: &Value) -> (Value, Value) {
    let project = &series["task"]["project_id"];
    let updated = store
        .request(
            "tasks.update",
            json!({
                "project_id": project,
                "task_id": series["task"]["id"],
                "expected_etag": series["etag"],
                "request_id": Uuid::new_v4(),
                "patch": {"status": "done"}
            }),
        )
        .unwrap();
    let listed = store
        .request(
            "tasks.list",
            json!({
                "project_id": project,
                "include_done": true
            }),
        )
        .unwrap();
    let history: Vec<_> = listed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row["task"]["extensions"][RECURRENCE_OCCURRENCE_KEY]["series_id"]
                == series["task"]["id"]
        })
        .collect();
    assert_eq!(history.len(), 1);
    (updated["task"].clone(), history[0]["task"].clone())
}

#[test]
fn recurrence_budget_preserves_full_extension_boundary_and_rejects_overflow() {
    let (_dir, store, project) = fixture();
    let mut params = series_parameters(&project);
    params["extensions"]["opaque"] = json!({"nested": ["", {"tag": "значение"}]});
    let padding = EXTENSIONS_LIMIT - serde_json::to_vec(&params["extensions"]).unwrap().len();
    params["extensions"]["opaque"]["nested"][0] = json!("x".repeat(padding));
    assert_eq!(
        serde_json::to_vec(&params["extensions"]).unwrap().len(),
        EXTENSIONS_LIMIT
    );

    let series = store.request("tasks.create", params.clone()).unwrap();
    let (updated, history) = complete(&store, &series);
    assert_eq!(updated["status"], "todo");
    assert_eq!(updated["extensions"], params["extensions"]);
    assert!(updated["planned_on"].as_str().unwrap() > "2024-01-01");
    assert_eq!(history["status"], "done");
    assert_eq!(history["description"], params["description"]);
    assert_eq!(history["outcome"], params["outcome"]);
    assert_eq!(
        history["extensions"]["opaque"],
        params["extensions"]["opaque"]
    );
    assert_eq!(
        history["extensions"][RECURRENCE_OCCURRENCE_KEY]["scheduled_on"],
        "2024-01-01"
    );
    assert!(serde_json::to_vec(&history["extensions"]).unwrap().len() > EXTENSIONS_LIMIT);

    params["request_id"] = json!(Uuid::new_v4());
    params["extensions"]["opaque"]["nested"][0] = json!("x".repeat(padding + 1));
    let error = store.request("tasks.create", params).unwrap_err();
    assert!(error.field_errors["extensions"].contains("16 KiB"));

    let mut oversized = history.clone();
    let mut ordinary = history["extensions"].as_object().unwrap().clone();
    ordinary.remove(RECURRENCE_OCCURRENCE_KEY);
    let remaining = EXTENSIONS_LIMIT - serde_json::to_vec(&ordinary).unwrap().len();
    oversized["extensions"]["opaque"]["nested"][0] = json!("x".repeat(padding + remaining + 1));
    let task: Task = decode(oversized).unwrap();
    assert!(task.validate().unwrap_err().field_errors["extensions"].contains("16 KiB"));

    let mut noncanonical = history.clone();
    let series_id: Uuid = decode(series["task"]["id"].clone()).unwrap();
    noncanonical["extensions"][RECURRENCE_OCCURRENCE_KEY]["series_id"] =
        json!(series_id.simple().to_string());
    let task: Task = decode(noncanonical).unwrap();
    assert!(task.validate().unwrap_err().field_errors["extensions"].contains("16 KiB"));

    let mut calendar_task = history.clone();
    calendar_task["source"] = json!({
        "kind": "calendar_rule",
        "key": "a".repeat(64),
        "source_id": Uuid::new_v4(),
        "rule_id": Uuid::new_v4(),
        "uid": "event",
        "occurrence_key": "2024-01-01",
        "start": "2024-01-01T10:00:00Z",
        "end": "2024-01-01T11:00:00Z",
        "timezone": "UTC",
        "sync_state": "active",
        "managed_fields": [],
        "last_applied_fields": {},
        "last_applied_content_hash": "b".repeat(64),
        "detached": false
    });
    let task: Task = decode(calendar_task).unwrap();
    assert!(task.validate().unwrap_err().field_errors["extensions"].contains("16 KiB"));

    let mut malformed = history;
    malformed["extensions"][RECURRENCE_OCCURRENCE_KEY]["payload"] = json!("x".repeat(200));
    let task: Task = decode(malformed).unwrap();
    assert!(
        task.validate()
            .unwrap_err()
            .field_errors
            .contains_key("extensions.pts.recurrence_occurrence")
    );
}

#[test]
fn recurrence_budget_preflights_serialized_completion_size() {
    let (_dir, store, project) = fixture();
    let mut params = series_parameters(&project);
    params["description"] = json!("\n".repeat(65_536));
    params["outcome"] = json!("");
    let base = Task::from_create(decode(params.clone()).unwrap(), Uuid::new_v4()).unwrap();
    let snapshot = base
        .recurrence_occurrence(Uuid::new_v4(), base.created_at.as_deref().unwrap())
        .unwrap();
    let available = TASK_LIMIT - serde_json::to_vec(&snapshot).unwrap().len();
    let result = "\n".repeat(available / 2) + &"x".repeat(available % 2);
    params["outcome"] = json!(result);
    let series = store.request("tasks.create", params.clone()).unwrap();
    let (_, history) = complete(&store, &series);
    assert_eq!(serde_json::to_vec(&history).unwrap().len(), TASK_LIMIT);
    let mut oversized: Task = decode(history).unwrap();
    oversized.outcome.push('x');
    assert!(oversized.validate().unwrap_err().field_errors["task"].contains("256 KiB"));

    let mut legacy: Task = decode(series["task"].clone()).unwrap();
    legacy.outcome.push('x');
    legacy.validate().unwrap();
    assert!(legacy.validate_recurrence_completion_size().is_err());
    params["request_id"] = json!(Uuid::new_v4());
    params["outcome"] = json!(legacy.outcome);
    let error = store.request("tasks.create", params).unwrap_err();
    assert!(error.field_errors["extensions.pts.recurrence"].contains("256 KiB"));
}
