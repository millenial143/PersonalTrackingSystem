use super::*;
#[test]
fn startup_periodic_and_trailing_debounce_are_bounded() {
    let start = Instant::now();
    let mut d = Deadline::new(start);
    assert!(d.due(start));
    d.finished(start);
    assert!(!d.due(start + Duration::from_secs(29)));
    assert!(d.due(start + Duration::from_secs(30)));
    d.changed(start + Duration::from_secs(1));
    d.changed(start + Duration::from_secs(2));
    assert!(!d.due(start + Duration::from_secs(3)));
    assert!(d.due(start + Duration::from_secs(4)));
    // Old queued signals cannot replace a later mutation time.
    d.changed(start);
    assert_eq!(
        d.wait(start + Duration::from_secs(3)),
        Duration::from_secs(1)
    );
    d.changed(start + Duration::from_secs(29));
    assert!(d.due(start + PERIOD));
}
#[test]
fn all_task_mutations_including_mcp_notify_but_reads_do_not() {
    for method in [
        "tasks.create",
        "tasks.update",
        "tasks.delete",
        "tasks.restore",
        "tasks.copy",
        "tasks.reorder",
        "projects.connect",
        "database.open",
        "database.create",
    ] {
        assert!(changes_database(method), "{method}");
    }
    for method in [
        "tasks.get",
        "tasks.list",
        "dashboard.get",
        "projects.list",
        "instructions.get",
        "access.update",
    ] {
        assert!(!changes_database(method), "{method}");
    }
}
#[test]
fn unconfigured_automatic_sync_is_an_offline_noop_and_context_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let info = pts_storage::Store::new(dir.path())
        .unwrap()
        .request("database.get", json!({}))
        .unwrap();
    let context = info["context"].as_str().unwrap();
    assert_eq!(
        request(dir.path(), context, "automatic", json!({})).unwrap()["skipped"],
        true
    );
    assert!(request(dir.path(), "stale", "automatic", json!({})).is_err());
    assert!(!dir.path().join("sync-settings.json").exists());
}
