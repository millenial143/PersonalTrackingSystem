use super::*;
#[test]
fn legacy_diary_identity_remains_readable_without_rewriting() {
    let id = Uuid::new_v4();
    let text = format!("---\nltt_file_id: {id}\n---\n\nOld note");
    assert_eq!(id_from_text(&text), Some(id));
    assert_eq!(with_identity(id, &text).unwrap(), text);
    assert!(with_identity(Uuid::new_v4(), &text).is_err());
    assert!(
        with_identity(id, "New note")
            .unwrap()
            .contains("pts_file_id:")
    );
}

fn settings(dir: &Path) -> Settings {
    Settings {
        server_id: Some(Uuid::new_v4()),
        diary_folder: dir.to_string_lossy().into(),
        ..Default::default()
    }
}
fn document(id: Uuid, revision: u64, text: &str) -> Document {
    Document {
        file: Meta {
            id,
            recording_id: Uuid::new_v4(),
            kind: "processed".into(),
            name: "note.md".into(),
            revision,
            sha256: digest(text),
            deleted: false,
            updated_at: "2026-12-10T00:00:00Z".into(),
        },
        text: Some(text.into()),
    }
}
#[test]
fn publish_checks_cas_preserves_previous_inode_and_never_overwrites_foreign_file() {
    let dir = tempfile::Builder::new()
        .prefix(".pts-diary-test-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    publish(dir.path(), "note.md", "original", None).unwrap();
    assert!(publish(dir.path(), "note.md", "foreign overwrite", None).is_err());
    assert!(publish(dir.path(), "note.md", "stale overwrite", Some("wrong")).is_err());
    assert_eq!(read_file(&dir.path().join("note.md")).unwrap(), "original");
    publish(dir.path(), "note.md", "edited", Some(&digest("original"))).unwrap();
    assert_eq!(read_file(&dir.path().join("note.md")).unwrap(), "edited");
    let backups: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".pts-previous-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(read_file(&backups[0].path()).unwrap(), "original");
}
#[test]
fn scan_tracks_renames_ignores_foreign_ids_and_rejects_duplicate_or_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let text = with_identity(id, "note").unwrap();
    fs::write(dir.path().join("renamed.md"), &text).unwrap();
    fs::write(
        dir.path().join("foreign.md"),
        with_identity(Uuid::new_v4(), "private").unwrap(),
    )
    .unwrap();
    let found = scan(dir.path(), &HashSet::from([id])).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[&id].0, "renamed.md");
    fs::write(dir.path().join("duplicate.md"), &text).unwrap();
    assert!(scan(dir.path(), &HashSet::from([id])).is_err());
    fs::remove_file(dir.path().join("duplicate.md")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("renamed.md"), dir.path().join("alias.md")).unwrap();
    assert!(scan(dir.path(), &HashSet::from([id])).is_err());
}
#[test]
fn conflict_refresh_keeps_both_original_versions_and_remote_delete_archives_local() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let settings = settings(dir.path());
    let id = Uuid::new_v4();
    let local = with_identity(id, "local").unwrap();
    let remote = with_identity(id, "server").unwrap();
    let mut m = Manifest::default();
    preserve_conflict(
        root.path(),
        &settings,
        dir.path(),
        &mut m,
        "note.md".into(),
        Some(local.clone()),
        document(id, 1, &remote),
    )
    .unwrap();
    preserve_conflict(
        root.path(),
        &settings,
        dir.path(),
        &mut m,
        "note.md".into(),
        Some("later local".into()),
        document(id, 2, &remote),
    )
    .unwrap();
    let history: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("sync-diary-conflict-")
        })
        .collect();
    assert_eq!(history.len(), 1);
    let archived: FileConflict = read_json(&history[0].path()).unwrap();
    assert_eq!(archived.local_text.as_deref(), Some(local.as_str()));
    assert_eq!(archived.current.text.as_deref(), Some(remote.as_str()));
    m.conflicts.clear();
    publish(dir.path(), "note.md", &local, None).unwrap();
    let mut doc = document(id, 3, &local);
    m.entries.insert(
        id,
        Entry {
            remote: doc.file.clone(),
            local_name: "note.md".into(),
            local_hash: Some(digest(&local)),
        },
    );
    doc.file.deleted = true;
    doc.text = None;
    install(
        root.path(),
        &settings,
        dir.path(),
        &mut m,
        doc,
        Some(("note.md".into(), local.clone())),
    )
    .unwrap();
    assert!(!dir.path().join("note.md").exists());
    assert!(fs::read_dir(dir.path()).unwrap().flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with(".pts-deleted-")
            && fs::read_to_string(e.path()).unwrap() == local
    }));
}
