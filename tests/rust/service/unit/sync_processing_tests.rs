use super::*;
fn config() -> Value {
    json!({"schema_version":2,"task_prompt":"task","diary_types":[{"id":"diary","name":"Дневник","enabled":true,"append_date":true,"correct_prompt":"correct {text}","themes_prompt":"themes {text}","title_prompt":"title {text}"}]})
}
#[test]
fn old_offline_draft_keeps_task_and_custom_types_but_replaces_json_prompts() {
    let mut old = config();
    old["schema_version"] = json!(1);
    old["task_prompt"] = json!("my offline task prompt");
    old["diary_types"][0]["id"] = json!("custom");
    old["diary_types"][0]["name"] = json!("Offline type");
    let fields = old["diary_types"][0].as_object_mut().unwrap();
    fields.remove("themes_prompt");
    fields.remove("title_prompt");
    fields.insert("metadata_prompt".into(), json!("old JSON"));
    migrate_draft(&mut old, &config()).unwrap();
    assert_eq!(old["schema_version"], 2);
    assert_eq!(old["task_prompt"], "my offline task prompt");
    assert_eq!(old["diary_types"][0]["id"], "custom");
    assert_eq!(old["diary_types"][0]["name"], "Offline type");
    assert_eq!(old["diary_types"][0]["themes_prompt"], "themes {text}");
    assert!(old["diary_types"][0].get("metadata_prompt").is_none());
}
#[test]
fn local_resolution_retains_remote_only_types_and_their_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings {
        server_id: Some(Uuid::new_v4()),
        ..Default::default()
    };
    let mut remote = config();
    let mut added = remote["diary_types"][0].clone();
    added["id"] = json!("accepted_type");
    added["correct_prompt"] = json!("keep remote prompt {text}");
    remote["diary_types"]
        .as_array_mut()
        .unwrap()
        .push(added.clone());
    let cache = Cache {
        current: Some(Envelope {
            etag: "one".into(),
            config: config(),
        }),
        pending: Some(Pending {
            request_id: Uuid::new_v4(),
            expected_etag: "one".into(),
            config: config(),
        }),
        conflict: Some(Envelope {
            etag: "two".into(),
            config: remote,
        }),
    };
    write_json(&path(dir.path(), &s).unwrap(), &cache).unwrap();
    let resolved = local(
        dir.path(),
        &s,
        "processing.resolve",
        &json!({"server_id":s.server_id,"local_hash":local_hash(&cache),"choice":"local"}),
    )
    .unwrap();
    assert_eq!(resolved["config"]["diary_types"][1], added);
    assert_eq!(resolved["config"]["task_prompt"], "task");
    assert_eq!(resolved["pending"], true);
}
#[test]
fn configuration_limits_match_server_before_any_offline_queue() {
    let mut c = config();
    c["task_prompt"] = json!("я".repeat(16384));
    assert!(validate(&c).is_ok());
    c["task_prompt"] = json!("я".repeat(16385));
    assert!(validate(&c).is_err());
    c = config();
    c["diary_types"][0]["name"] = json!("😀".repeat(100));
    assert!(validate(&c).is_ok());
    c["diary_types"][0]["name"] = json!("😀".repeat(101));
    assert!(validate(&c).is_err());
    c = config();
    c["diary_types"][0]["name"] = json!("line\nname");
    assert!(validate(&c).is_err());
    c = config();
    c["task_prompt"] = json!("invalid\0prompt");
    assert!(validate(&c).is_err());
    c = config();
    c["unexpected"] = json!(true);
    assert!(validate(&c).is_err());
    c = config();
    c["diary_types"][0]["unexpected"] = json!(true);
    assert!(validate(&c).is_err());
}
#[test]
fn offline_draft_is_server_scoped_durable_and_requires_explicit_cas_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let s = Settings {
        server_id: Some(Uuid::new_v4()),
        ..Default::default()
    };
    write_json(
        &path(dir.path(), &s).unwrap(),
        &Cache {
            current: Some(Envelope {
                etag: "one".into(),
                config: config(),
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let v = local(dir.path(), &s, "processing.get", &json!({})).unwrap();
    let mut c = config();
    c["task_prompt"] = json!("edited");
    let params = json!({"server_id":s.server_id,"local_hash":v["local_hash"],"config":c});
    assert_eq!(
        local(dir.path(), &s, "processing.save", &params).unwrap()["pending"],
        true
    );
    assert!(local(dir.path(), &s, "processing.save", &params).is_err());
    let mut cache = load(dir.path(), &s).unwrap();
    assert_eq!(cache.pending.as_ref().unwrap().config, c);
    cache.conflict = Some(Envelope {
        etag: "two".into(),
        config: config(),
    });
    write_json(&path(dir.path(), &s).unwrap(), &cache).unwrap();
    let v = local(dir.path(), &s, "processing.get", &json!({})).unwrap();
    let resolved = local(
        dir.path(),
        &s,
        "processing.resolve",
        &json!({"server_id":s.server_id,"local_hash":v["local_hash"],"choice":"local"}),
    )
    .unwrap();
    assert_eq!(resolved["config"], c);
    assert!(resolved["conflict"].is_null());
    assert_eq!(
        load(dir.path(), &s).unwrap().pending.unwrap().expected_etag,
        "two"
    );
    let other = Settings {
        server_id: Some(Uuid::new_v4()),
        ..Default::default()
    };
    assert!(local(dir.path(), &other, "processing.get", &json!({})).unwrap()["config"].is_null());
}
