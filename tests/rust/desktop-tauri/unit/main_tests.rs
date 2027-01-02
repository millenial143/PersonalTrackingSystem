#[test]
fn overview_is_readable_without_exposing_other_service_commands() {
    assert!(super::interface_method_allowed("dashboard.get"));
    assert!(super::interface_method_allowed("tasks.update"));
    assert!(super::interface_method_allowed("tasks.delete"));
    assert!(super::interface_method_allowed("database.open"));
    assert!(super::interface_method_allowed("instructions.apply"));
    assert!(!super::interface_method_allowed("files.write"));
    assert!(!super::interface_method_allowed("service.stop"));
    assert!(!super::interface_method_allowed("data.move"));
    assert!(!super::interface_method_allowed("unknown"));
}
use super::*;
#[test]
fn folder_open_uses_one_literal_argument_and_rejects_personal_or_wrong_project() {
    let path = std::path::Path::new("/tmp/Проект с пробелами;$(touch no)");
    let command = folder_command(path);
    assert_eq!(
        std::path::Path::new(command.get_program())
            .file_name()
            .unwrap(),
        "xdg-open"
    );
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        vec![path.as_os_str()]
    );
    assert!(
        checked_project_folder(&json!({"project_id":"one","canonical_path":""}), "one").is_err()
    );
    assert!(
        checked_project_folder(
            &json!({"project_id":"other","canonical_path":"/tmp"}),
            "one"
        )
        .is_err()
    );
}
#[test]
fn folder_open_rejects_missing_files_and_symlinks() {
    let root = std::env::temp_dir().join(format!(
        "pts-open-folder-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let view = |path: &std::path::Path| json!({"project_id":"one","canonical_path":path});
    assert_eq!(checked_project_folder(&view(&root), "one").unwrap(), root);
    let file = root.join("file");
    std::fs::write(&file, "text").unwrap();
    assert!(checked_project_folder(&view(&file), "one").is_err());
    assert!(checked_project_folder(&view(&root.join("missing")), "one").is_err());
    let link = root.join("link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    assert!(checked_project_folder(&view(&link), "one").is_err());
    std::fs::remove_dir_all(&root).unwrap();
}
#[test]
fn client_configuration_keeps_paths_as_arguments_and_contains_no_credential() {
    let config = configuration(
        std::path::Path::new("/home/user/Мои приложения/Personal Tracking System.AppImage"),
        std::path::Path::new("/home/user/Мои данные"),
        "79b85c73-2137-4550-9da2-e1b3e87d56fc",
    );
    let server = &config["mcpServers"]["personal-tracking-system"];
    assert_eq!(
        server["command"],
        "/home/user/Мои приложения/Personal Tracking System.AppImage"
    );
    assert_eq!(
        server["args"],
        json!([
            "--pts-cli",
            "mcp",
            "--profile",
            "79b85c73-2137-4550-9da2-e1b3e87d56fc",
            "--data-dir",
            "/home/user/Мои данные"
        ])
    );
    assert_eq!(server.as_object().unwrap().len(), 2);
    assert!(server.get("env").is_none());
}
