use super::*;
#[test]
fn planned_dates_validate_and_preserve_unrelated_changes() {
    let create = decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Plan","extensions":{"pts.planned_dates":["2026-12-01","2026-12-03"]}})).unwrap();
    let mut task = Task::from_create(create, Uuid::new_v4()).unwrap();
    assert_eq!(task.planned_on.as_deref(), Some("2026-12-01"));
    assert_eq!(task_planned_dates(&task), vec!["2026-12-01", "2026-12-03"]);
    task.apply(decode(serde_json::json!({"description":"Edited by an old client"})).unwrap())
        .unwrap();
    assert_eq!(task_planned_dates(&task).len(), 2);
    let round_trip: Task = serde_json::from_value(serde_json::to_value(&task).unwrap()).unwrap();
    round_trip.validate().unwrap();
    task.apply(decode(serde_json::json!({"planned_on":"2026-12-05"})).unwrap())
        .unwrap();
    assert!(!task.extensions.contains_key(PLANNED_DATES_KEY));
    assert_eq!(task_planned_dates(&task), vec!["2026-12-05"]);
    task.apply(
        decode(serde_json::json!({"extensions":{"pts.planned_dates":["2026-12-06","2026-12-07"]}}))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(task.planned_on.as_deref(), Some("2026-12-06"));
    task.apply(decode(serde_json::json!({"planned_on":null})).unwrap())
        .unwrap();
    assert!(task_planned_dates(&task).is_empty());
}
#[test]
fn planned_dates_reject_invalid_noncanonical_values() {
    for dates in [
        serde_json::json!(null),
        serde_json::json!("2026-12-01"),
        serde_json::json!([1]),
        serde_json::json!(["2026-02-30"]),
        serde_json::json!(["2026-12-01", "2026-12-01"]),
        serde_json::json!(["2026-12-03", "2026-12-01"]),
    ] {
        let create = decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Plan","extensions":{"pts.planned_dates":dates}})).unwrap();
        assert!(Task::from_create(create, Uuid::new_v4()).is_err());
    }
}
#[test]
fn title_updates_preserve_spaces_and_validate_raw_length() {
    let create = decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Title"})).unwrap();
    let mut task = Task::from_create(create, Uuid::new_v4()).unwrap();
    task.apply(decode(serde_json::json!({"title":"  Title  "})).unwrap())
        .unwrap();
    assert_eq!(task.title, "  Title  ");
    task.validate().unwrap();
    for title in ["   ".to_owned(), format!(" {} ", "😀".repeat(299))] {
        let mut next = task.clone();
        assert!(
            next.apply(decode(serde_json::json!({"title":title})).unwrap())
                .is_err()
        );
    }
    task.apply(decode(serde_json::json!({"title":"😀".repeat(300)})).unwrap())
        .unwrap();
    assert_eq!(task.title.chars().count(), 300);
}
#[test]
fn ideas_are_boolean_and_exclusive_with_effective_inactivity() {
    for extensions in [
        serde_json::json!({"pts.idea": "true"}),
        serde_json::json!({"pts.idea": null}),
        serde_json::json!({"pts.idea": true, "pts.inactive": true}),
        serde_json::json!({"pts.idea": true, "ltt.inactive": true}),
    ] {
        let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Idea","extensions":extensions})).unwrap();
        assert!(Task::from_create(input, Uuid::new_v4()).is_err());
    }
    for extensions in [
        serde_json::json!({}),
        serde_json::json!({"pts.idea": false, "ltt.inactive": true}),
        serde_json::json!({"pts.idea": true}),
        serde_json::json!({"pts.idea": true, "ltt.inactive": true, "pts.inactive": false}),
        serde_json::json!({"pts.idea": true, "pts.inactive": "legacy invalid value"}),
    ] {
        let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Idea","extensions":extensions})).unwrap();
        assert!(Task::from_create(input, Uuid::new_v4()).is_ok());
    }
}
#[test]
fn agent_origin_is_an_optional_independent_boolean() {
    for value in [serde_json::json!(true), serde_json::json!(false)] {
        let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Agent","extensions":{"pts.from_agent":value,"pts.requires_user":true,"pts.idea":true}})).unwrap();
        assert!(Task::from_create(input, Uuid::new_v4()).is_ok());
    }
    for value in [
        serde_json::json!(null),
        serde_json::json!("true"),
        serde_json::json!(1),
    ] {
        let input = decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Agent","extensions":{"pts.from_agent":value}})).unwrap();
        assert!(Task::from_create(input, Uuid::new_v4()).is_err());
    }
}
#[test]
fn legacy_extension_flags_preserve_existing_tasks() {
    let mut flags = serde_json::json!({"ltt.inactive": true, "ltt.requires_user": true})
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(task_extension_flag(&flags, "inactive"), Some(true));
    assert_eq!(task_extension_flag(&flags, "requires_user"), Some(true));
    flags.insert("pts.inactive".into(), serde_json::json!(false));
    assert_eq!(task_extension_flag(&flags, "inactive"), Some(false));
    for key in ["ltt.requires_user", "pts.requires_user"] {
        let mut create = serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Legacy","extensions":{}});
        create["extensions"][key] = serde_json::json!("true");
        assert!(Task::from_create(decode(create).unwrap(), Uuid::new_v4()).is_err());
    }
}

#[test]
fn duplicate_keys_at_any_depth_and_unknown_fields_rejected() {
    assert!(strict_json(br#"{"extensions":{"a":1,"a":2}}"#).is_err());
    let value = serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"ok","actor":"admin"});
    assert!(decode::<CreateTask>(value).is_err());
}
#[test]
fn title_casefold_tags_dates_and_status_consistency() {
    let mut create:CreateTask=decode(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"  Тест  ","tags":["Straße","STRASSE"]})).unwrap();
    assert!(Task::from_create(create.clone(), Uuid::new_v4()).is_err());
    create.tags.clear();
    create.planned_on = Some("2026-02-30".into());
    assert!(Task::from_create(create.clone(), Uuid::new_v4()).is_err());
    create.planned_on = None;
    let mut task = Task::from_create(create, Uuid::new_v4()).unwrap();
    task.status = TaskStatus::Done;
    assert!(task.validate().is_err());
}
#[test]
fn outcome_rules_preserve_historical_done_and_validate_utf8_limit() {
    let create = || {
        decode::<CreateTask>(serde_json::json!({"project_id":Uuid::new_v4(),"request_id":Uuid::new_v4(),"title":"Outcome"})).unwrap()
    };
    let mut task = Task::from_create(create(), Uuid::new_v4()).unwrap();
    let patch = |value| decode::<TaskPatch>(value).unwrap();
    assert!(
        task.apply(patch(
            serde_json::json!({"status":"done","outcome":" \n\t"})
        ))
        .is_err()
    );
    assert_eq!(task.status, TaskStatus::Todo);
    task.apply(patch(
        serde_json::json!({"status":"done","outcome":"Результат проверен"}),
    ))
    .unwrap();
    assert!(
        task.apply(patch(serde_json::json!({"outcome":"  "})))
            .is_err()
    );
    task.apply(patch(serde_json::json!({"status":"todo"})))
        .unwrap();
    assert_eq!(task.outcome, "Результат проверен");
    assert!(task.completed_at.is_none());
    task.apply(patch(serde_json::json!({"status":"done"})))
        .unwrap();
    let mut historical = serde_json::to_value(&task).unwrap();
    historical.as_object_mut().unwrap().remove("outcome");
    let mut historical: Task = decode(historical).unwrap();
    historical.validate().unwrap();
    historical
        .apply(patch(serde_json::json!({"description":"Historical edit"})))
        .unwrap();
    assert_eq!(historical.status, TaskStatus::Done);
    assert_eq!(historical.outcome, "");
    historical
        .apply(patch(serde_json::json!({"status":"todo"})))
        .unwrap();
    assert!(
        historical
            .apply(patch(serde_json::json!({"status":"done"})))
            .is_err()
    );
    assert!(decode::<TaskPatch>(serde_json::json!({"outcome":null})).is_err());
    let mut input = create();
    input.outcome = "я".repeat(32768);
    Task::from_create(input.clone(), Uuid::new_v4()).unwrap();
    input.outcome.push('я');
    assert!(Task::from_create(input, Uuid::new_v4()).is_err());
}
#[test]
fn saved_schema_requires_nullable_fields() {
    let schema = schemars::schema_for!(Task);
    let value = serde_json::to_value(schema).unwrap();
    assert!(
        value["required"]
            .as_array()
            .unwrap()
            .contains(&Value::String("source".into()))
    );
    assert!(
        value["properties"]["source"]["anyOf"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["type"] == "null")
    );
}
