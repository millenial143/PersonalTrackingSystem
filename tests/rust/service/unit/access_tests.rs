use super::*;
fn connect_project(paths: &Paths, name: &str) -> Uuid {
    let folder = paths.data.join(name);
    fs::create_dir_all(&folder).unwrap();
    let result = pts_storage::Store::new(&paths.data)
        .unwrap()
        .request(
            "projects.connect",
            json!({"path":folder,"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    Uuid::parse_str(result["project_id"].as_str().unwrap()).unwrap()
}
fn create_auto(paths: &Paths, ids: &[Uuid], automatic: bool) -> ProfileView {
    decode(
        owner_request(
            paths,
            "access.create",
            json!({
                "request_id":Uuid::new_v4(),"name":"Agent","project_ids":ids,
                "auto_add_projects":automatic,"write":false,"project_context":false
            }),
        )
        .unwrap(),
    )
    .unwrap()
}
fn update_settings(paths: &Paths, current: &ProfileView, changes: Value) -> ProfileView {
    let p = &current.profile;
    let mut params = json!({"request_id":Uuid::new_v4(),"profile_id":p.id,
        "expected_etag":current.etag,"name":p.name,"project_ids":p.project_ids,
        "auto_add_projects":p.auto_add_projects,"write":p.write,
        "project_context":p.project_context,"enabled":p.enabled});
    for (key, value) in changes.as_object().unwrap() {
        params[key] = value.clone();
    }
    decode(owner_request(paths, "access.update", params).unwrap()).unwrap()
}
fn current_profile(paths: &Paths, id: Uuid) -> ProfileView {
    let list: AccessList = decode(owner_request(paths, "access.list", json!({})).unwrap()).unwrap();
    list.profiles
        .into_iter()
        .find(|p| p.profile.id == id)
        .unwrap()
}
#[test]
fn auto_add_grants_only_new_projects_and_preserves_manual_removal_and_rights() {
    let (_root, paths, personal) = setup();
    let existing = connect_project(&paths, "existing");
    let first = create_auto(&paths, &[personal], true);
    let fixed = create_auto(&paths, &[personal], false);
    let added = connect_project(&paths, "new");
    // A live MCP authorization sees a newly connected project without a UI
    // settings refresh, reconnect or another owner write.
    let granted = authorize(
        &paths,
        first.profile.id,
        "tasks.list",
        &mut json!({"project_id":added}),
    )
    .unwrap();
    assert!(granted.project_ids.contains(&added));
    assert!(!granted.project_ids.contains(&existing));
    assert!(!granted.write && !granted.project_context);
    assert!(matches!(
        authorize(
            &paths,
            first.profile.id,
            "tasks.create",
            &mut json!({"project_id":added})
        )
        .unwrap_err()
        .code,
        ErrorCode::AccessDenied
    ));
    assert!(matches!(
        authorize(
            &paths,
            fixed.profile.id,
            "tasks.list",
            &mut json!({"project_id":added})
        )
        .unwrap_err()
        .code,
        ErrorCode::AccessDenied
    ));
    let fresh = current_profile(&paths, first.profile.id);
    assert_ne!(fresh.etag, first.etag);
    assert_eq!(current_profile(&paths, first.profile.id).etag, fresh.etag);
    let stale = json!({"request_id":Uuid::new_v4(),"profile_id":first.profile.id,"expected_etag":first.etag,
        "name":"stale","project_ids":[personal],"auto_add_projects":true,"write":false,"project_context":false,"enabled":true});
    assert!(matches!(
        owner_request(&paths, "access.update", stale)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    ));
    let removed = update_settings(&paths, &fresh, json!({"project_ids":[personal]}));
    assert!(
        !current_profile(&paths, first.profile.id)
            .profile
            .project_ids
            .contains(&added)
    );
    assert_eq!(connect_project(&paths, "new"), added);
    assert!(matches!(
        authorize(
            &paths,
            first.profile.id,
            "tasks.list",
            &mut json!({"project_id":added})
        )
        .unwrap_err()
        .code,
        ErrorCode::AccessDenied
    ));
    assert_eq!(current_profile(&paths, first.profile.id).etag, removed.etag);
}
#[test]
fn auto_add_enable_disable_and_reenable_snapshot_existing_catalog() {
    let (_root, paths, personal) = setup();
    let first = create_auto(&paths, &[personal], false);
    let before = connect_project(&paths, "before-enable");
    let enabled = update_settings(&paths, &first, json!({"auto_add_projects":true}));
    assert!(!enabled.profile.project_ids.contains(&before));
    let after = connect_project(&paths, "after-enable");
    let granted = current_profile(&paths, first.profile.id);
    assert!(granted.profile.project_ids.contains(&after));
    let disabled = update_settings(&paths, &granted, json!({"auto_add_projects":false}));
    assert!(disabled.profile.project_ids.contains(&after));
    let while_off = connect_project(&paths, "while-off");
    assert_eq!(
        current_profile(&paths, first.profile.id).etag,
        disabled.etag
    );
    let enabled = update_settings(&paths, &disabled, json!({"auto_add_projects":true}));
    assert!(!enabled.profile.project_ids.contains(&while_off));
    let revoked: ProfileView = decode(owner_request(&paths, "access.revoke", json!({"request_id":Uuid::new_v4(),"profile_id":first.profile.id,"expected_etag":enabled.etag})).unwrap()).unwrap();
    let while_revoked = connect_project(&paths, "while-revoked");
    assert_eq!(current_profile(&paths, first.profile.id).etag, revoked.etag);
    let resumed = update_settings(&paths, &revoked, json!({"enabled":true}));
    assert!(!resumed.profile.project_ids.contains(&while_revoked));
    let newest = connect_project(&paths, "after-resume");
    assert!(
        current_profile(&paths, first.profile.id)
            .profile
            .project_ids
            .contains(&newest)
    );
}
#[test]
fn auto_add_stays_bound_to_original_database() {
    let (_root, paths, personal) = setup();
    let first = create_auto(&paths, &[personal], true);
    let store = pts_storage::Store::new(&paths.data).unwrap();
    let initial = store.request("database.get", json!({})).unwrap();
    prepare_database_switch(&paths).unwrap();
    store
        .request(
            "database.create",
            json!({"path":paths.data.join("other.sqlite3"),"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let unrelated = connect_project(&paths, "other-database-project");
    assert_eq!(
        owner_request(&paths, "access.list", json!({})).unwrap()["profiles"],
        json!([])
    );
    assert!(matches!(
        authorize(&paths, first.profile.id, "projects.list", &mut json!({}))
            .unwrap_err()
            .code,
        ErrorCode::AccessDenied
    ));
    assert!(
        !profile(&paths, first.profile.id)
            .unwrap()
            .project_ids
            .contains(&unrelated)
    );
    prepare_database_switch(&paths).unwrap();
    store
        .request(
            "database.open",
            json!({"path":initial["path"],"request_id":Uuid::new_v4()}),
        )
        .unwrap();
    let same_db = connect_project(&paths, "original-database-project");
    let current = current_profile(&paths, first.profile.id);
    assert!(current.profile.project_ids.contains(&same_db));
    assert!(!current.profile.project_ids.contains(&unrelated));
}
#[test]
fn old_profiles_and_receipts_default_to_manual_and_remain_replayable() {
    let (_root, paths, personal) = setup();
    let id = Uuid::new_v4();
    let request = json!({"request_id":id,"name":"Legacy","project_ids":[personal]});
    let first = owner_request(&paths, "access.create", request.clone()).unwrap();
    let mut old = serde_json::to_value(load(&paths).unwrap()).unwrap();
    old.as_object_mut()
        .unwrap()
        .remove("auto_add_seen_projects");
    old["profiles"][0]
        .as_object_mut()
        .unwrap()
        .remove("auto_add_projects");
    old["pending"]["receipt"]["params"]
        .as_object_mut()
        .unwrap()
        .remove("auto_add_projects");
    old["pending"]["receipt"]["result"]["profile"]
        .as_object_mut()
        .unwrap()
        .remove("auto_add_projects");
    write_json(&paths.data.join("profiles.json"), &old).unwrap();
    let added = connect_project(&paths, "later");
    let replayed = owner_request(&paths, "access.create", request.clone()).unwrap();
    assert_eq!(replayed, first);
    // The same old format also occurs in finalized receipt files, not just
    // the recoverable pending slot in profiles.json.
    write_json(
        &paths
            .data
            .join("access-receipts")
            .join(format!("{id}.json")),
        &old["pending"]["receipt"],
    )
    .unwrap();
    old["pending"] = Value::Null;
    write_json(&paths.data.join("profiles.json"), &old).unwrap();
    assert_eq!(
        owner_request(&paths, "access.create", request.clone()).unwrap(),
        first
    );
    let current = current_profile(&paths, id);
    assert!(!current.profile.auto_add_projects);
    assert!(!current.profile.project_ids.contains(&added));
    let mut different = request;
    different["auto_add_projects"] = json!(true);
    assert!(matches!(
        owner_request(&paths, "access.create", different)
            .unwrap_err()
            .code,
        ErrorCode::IdempotencyMismatch
    ));
}
#[test]
fn missing_auto_add_snapshot_recovers_without_granting_existing_projects() {
    let (_root, paths, personal) = setup();
    let first = create_auto(&paths, &[personal], true);
    let mut state = load(&paths).unwrap();
    state.auto_add_seen_projects.clear();
    write_json(&paths.data.join("profiles.json"), &state).unwrap();
    let existing = connect_project(&paths, "before-recovery");
    let recovered = current_profile(&paths, first.profile.id);
    assert!(!recovered.profile.project_ids.contains(&existing));
    assert_eq!(recovered.etag, first.etag);
    let future = connect_project(&paths, "after-recovery");
    assert!(
        current_profile(&paths, first.profile.id)
            .profile
            .project_ids
            .contains(&future)
    );
}
fn setup() -> (tempfile::TempDir, Paths, Uuid) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let paths = Paths::new(dir.path(), true).unwrap();
    let projects = pts_storage::Store::new(dir.path())
        .unwrap()
        .request("projects.list", json!({}))
        .unwrap();
    let id = Uuid::parse_str(projects["personal_project_id"].as_str().unwrap()).unwrap();
    (dir, paths, id)
}
#[test]
fn profile_receipts_normalize_and_do_not_resurrect_revoked_settings() {
    let (_root, paths, id) = setup();
    let request_id = Uuid::new_v4();
    let request = json!({"request_id":request_id,"name":" Reader ","project_ids":[id,id]});
    let first = owner_request(&paths, "access.create", request.clone()).unwrap();
    let same=owner_request(&paths,"access.create",json!({"request_id":request_id,"name":"Reader","project_ids":[id],"write":false,"project_context":false})).unwrap();
    assert_eq!(first, same);
    let revoked = owner_request(
        &paths,
        "access.revoke",
        json!({"request_id":Uuid::new_v4(),"profile_id":request_id,"expected_etag":first["etag"]}),
    )
    .unwrap();
    assert_eq!(revoked["profile"]["enabled"], false);
    assert_eq!(
        owner_request(&paths, "access.create", request.clone()).unwrap(),
        first
    );
    assert!(!profile(&paths, request_id).unwrap().enabled);
    fs::remove_file(
        paths
            .data
            .join("access-receipts")
            .join(format!("{request_id}.json")),
    )
    .unwrap();
    assert!(owner_request(&paths, "access.create", request).is_err());
    assert!(!profile(&paths, request_id).unwrap().enabled);
}
#[test]
fn profile_secret_permissions_and_no_owner_or_unselected_operations() {
    let (_root, paths, id) = setup();
    let first = owner_request(
        &paths,
        "access.create",
        json!({"request_id":Uuid::new_v4(),"name":"Reader","project_ids":[id]}),
    )
    .unwrap();
    let pid = Uuid::parse_str(first["profile"]["id"].as_str().unwrap()).unwrap();
    let secret = credential(&paths, &pid.to_string()).unwrap();
    assert!(!first.to_string().contains(&secret));
    assert_eq!(
        fs::metadata(credential_path(&paths, pid)).unwrap().mode() & 0o777,
        0o600
    );
    for method in [
        "system.stop",
        "probe.write",
        "access.list",
        "access.create",
        "projects.connect",
        "tasks.create",
        "tasks.reorder",
        "database.get",
        "database.create",
        "database.open",
        "database.export",
        "instructions.get",
        "instructions.update",
        "instructions.status",
        "instructions.apply",
    ] {
        assert!(matches!(
            authorize(&paths, pid, method, &mut json!({"project_id":id}))
                .unwrap_err()
                .code,
            ErrorCode::AccessDenied
        ));
    }
    assert!(
        authorize(
            &paths,
            pid,
            "tasks.get",
            &mut json!({"project_id":Uuid::new_v4(),"task_id":Uuid::new_v4()})
        )
        .is_err()
    );
    assert!(
        authorize(
            &paths,
            pid,
            "dashboard.get",
            &mut json!({"filters":{"project_id":Uuid::new_v4()}})
        )
        .is_err()
    );
    fs::set_permissions(
        credential_path(&paths, pid),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(credential(&paths, &pid.to_string()).is_err());
    fs::set_permissions(
        credential_path(&paths, pid),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    fs::remove_file(credential_path(&paths, pid)).unwrap();
    std::os::unix::fs::symlink(
        paths.data.join("profiles.json"),
        credential_path(&paths, pid),
    )
    .unwrap();
    assert!(credential(&paths, &pid.to_string()).is_err());
    assert!(credential(&paths, "../../owner").is_err());
}
#[test]
fn audit_does_not_change_etag_and_redaction_preserves_diagnostics() {
    let (_root, paths, id) = setup();
    let first: ProfileView = decode(
        owner_request(
            &paths,
            "access.create",
            json!({"request_id":Uuid::new_v4(),"name":"Reader","project_ids":[id]}),
        )
        .unwrap(),
    )
    .unwrap();
    audit(&paths, first.profile.id, Some(&denied()));
    let next = view(&paths, first.profile.clone()).unwrap();
    assert_eq!(first.etag, next.etag);
    assert!(next.last_used_at.is_some());
    assert_eq!(next.last_error.as_deref(), Some("ACCESS_DENIED"));
    let mut data = json!({"diagnostics":[{"path":"/private/file.json","code":"IO_ERROR","message":"failed /private"}],"task":{"file_links":[{"path":"secret/file","label":"x"}]}});
    redact(&mut data, &first.profile);
    assert_eq!(data["diagnostics"].as_array().unwrap().len(), 1);
    assert_eq!(data["diagnostics"][0]["code"], "IO_ERROR");
    assert!(!data.to_string().contains("/private"));
    assert_eq!(data["task"]["file_links"], json!([]));
}
