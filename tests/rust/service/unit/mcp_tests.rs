use super::*;
#[test]
fn origin_is_added_only_to_mcp_creation_and_preserves_extension_data() {
    let input = json!({"extensions":{"pts.planned_dates":["2026-12-01","2026-12-03"],"custom":42,"pts.from_agent":false}});
    let marked = agent_parameters(method("ltt_create_task").unwrap(), input.clone());
    assert_eq!(marked["extensions"]["pts.from_agent"], true);
    assert_eq!(marked["extensions"]["custom"], 42);
    assert_eq!(
        marked["extensions"]["pts.planned_dates"],
        input["extensions"]["pts.planned_dates"]
    );
    assert_eq!(agent_parameters("tasks.create", input.clone()), marked);
    assert_eq!(agent_parameters("tasks.create", marked.clone()), marked);
    assert_eq!(agent_parameters("tasks.update", input.clone()), input);
    assert_eq!(
        agent_parameters("tasks.create", json!({"extensions":[]}))["extensions"],
        json!([])
    );
}
#[test]
fn legacy_tools_resolve_to_the_same_restricted_methods() {
    let bridge = Bridge {
        data_dir: PathBuf::from("/not-opened"),
        profile_id: String::new(),
    };
    for tool in tools() {
        let legacy = tool.name.replacen("pts_", "ltt_", 1);
        assert_eq!(method(&legacy), method(&tool.name));
        let descriptor = bridge.get_tool(&legacy).unwrap();
        assert_eq!(descriptor.name, legacy);
        assert_eq!(descriptor.input_schema, tool.input_schema);
    }
    assert!(method("ltt_connect_project").is_none());
}

#[test]
fn inactive_task_guidance_is_in_every_task_tool() {
    for tool in tools() {
        let description = tool.description.as_deref().unwrap();
        if matches!(tool.name.as_ref(), "pts_list_projects" | "pts_get_project") {
            assert!(!description.contains(INACTIVE_TASK_NOTICE));
            assert!(!description.contains(IDEA_TASK_NOTICE));
        } else {
            assert!(description.contains(INACTIVE_TASK_NOTICE));
            assert!(description.contains(IDEA_TASK_NOTICE));
        }
    }
}
#[test]
fn tool_surface_uses_domain_schemas_and_no_owner_operations() {
    let tools = tools();
    assert_eq!(tools.len(), 11);
    for tool in tools {
        assert!(method(&tool.name).is_some());
        assert_eq!(
            tool.input_schema.get("additionalProperties"),
            Some(&json!(false))
        );
        assert!(tool.description.unwrap().contains(DATA_NOTICE));
        assert_eq!(tool.annotations.unwrap().open_world_hint, Some(false));
    }
    assert!(method("access.create").is_none());
    assert!(method("projects.connect").is_none());
    assert!(method("system.stop").is_none());
}
