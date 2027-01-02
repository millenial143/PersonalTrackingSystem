use super::*;
#[test]
fn legacy_sqlite_identity_is_accepted_without_rewriting() {
    let root = tempfile::tempdir().unwrap();
    let (connection, selected_database) = selected(root.path()).unwrap();
    connection
        .pragma_update(None, "application_id", LEGACY_APPLICATION_ID)
        .unwrap();
    drop(connection);
    let (connection, reopened) = selected(root.path()).unwrap();
    assert_eq!(selected_database.database_id, reopened.database_id);
    let identity: i64 = connection
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    assert_eq!(identity, LEGACY_APPLICATION_ID);
}

#[test]
fn legacy_marker_is_read_only_and_conflicting_markers_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let legacy = root.path().join(".ltt-project.json");
    let bytes = serde_json::to_vec(&Marker {
        schema_version: 1,
        project_id: id,
    })
    .unwrap();
    fs::write(&legacy, &bytes).unwrap();
    ensure_marker(root.path(), id).unwrap();
    assert_eq!(project_marker(root.path()).unwrap().unwrap().project_id, id);
    assert_eq!(fs::read(&legacy).unwrap(), bytes);
    assert!(!root.path().join(".pts-project.json").exists());
    fs::write(
        root.path().join(".pts-project.json"),
        serde_json::to_vec(&Marker {
            schema_version: 1,
            project_id: Uuid::new_v4(),
        })
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        project_marker(root.path()).err().unwrap().code,
        ErrorCode::Conflict
    ));
}
