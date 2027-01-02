use super::*;
#[test]
fn binary_tree_and_paths_and_inode_protection() {
    let d = tempfile::tempdir().unwrap();
    let s = Settings {
        diary_folder: d.path().to_str().unwrap().into(),
        ..Default::default()
    };
    let base = folder(&s).unwrap();
    fs::create_dir(d.path().join("Recordings")).unwrap();
    let bytes = [0, 255, 1, 128, 0];
    fs::write(d.path().join("Recordings/аудио.mp3"), bytes).unwrap();
    assert_eq!(
        scan(&base).unwrap()["Recordings/аудио.mp3"],
        (pts_storage::hash(&bytes), 5)
    );
    for p in [
        "../escape",
        "/absolute",
        "a//b",
        "a/../b",
        "a\\b",
        ".pts-hidden/x",
    ] {
        assert!(validate_path(p).is_err());
    }
    std::os::unix::fs::symlink("/tmp", d.path().join("escape")).unwrap();
    assert!(scan(&base).is_err());
    fs::remove_file(d.path().join("escape")).unwrap();
    fs::hard_link(
        d.path().join("Recordings/аудио.mp3"),
        d.path().join("hard.mp3"),
    )
    .unwrap();
    assert!(scan(&base).is_err());
}
#[test]
fn publish_keeps_binary_previous_version_and_never_clobbers() {
    let d = tempfile::tempdir().unwrap();
    let r = tempfile::tempdir().unwrap();
    let s = Settings {
        diary_folder: d.path().to_str().unwrap().into(),
        ..Default::default()
    };
    let base = folder(&s).unwrap();
    let spool = r.path().join("bytes");
    fs::write(&spool, [255, 0, 254]).unwrap();
    publish(&base, "Notes/заметка.md", &spool, None).unwrap();
    assert!(publish(&base, "Notes/заметка.md", &spool, None).is_err());
    let old = read_local(&base, "Notes/заметка.md").unwrap().0;
    fs::write(&spool, [128, 0, 127]).unwrap();
    assert!(publish(&base, "Notes/заметка.md", &spool, Some("stale")).is_err());
    publish(&base, "Notes/заметка.md", &spool, Some(&old)).unwrap();
    assert_eq!(
        fs::read(d.path().join("Notes/заметка.md")).unwrap(),
        [128, 0, 127]
    );
    assert!(
        fs::read_dir(d.path().join("Notes"))
            .unwrap()
            .flatten()
            .any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with(".pts-previous-")
                && fs::read(e.path()).unwrap() == [255, 0, 254])
    );
}
#[test]
fn workspace_filesystem_publish_archive_and_rename_preserve_bytes() {
    let d = tempfile::Builder::new()
        .prefix(".pts-assets-test-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR"))
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let spool = root.path().join("bytes");
    let s = Settings {
        diary_folder: d.path().to_str().unwrap().into(),
        ..Default::default()
    };
    let base = folder(&s).unwrap();
    fs::write(&spool, [255, 0, 1]).unwrap();
    publish(&base, "Notes/note.md", &spool, None).unwrap();
    let old = read_local(&base, "Notes/note.md").unwrap().0;
    fs::write(&spool, [128, 0, 2]).unwrap();
    publish(&base, "Notes/note.md", &spool, Some(&old)).unwrap();
    let new = read_local(&base, "Notes/note.md").unwrap().0;
    publish(&base, "Notes/renamed.md", &spool, None).unwrap();
    archive(&base, "Notes/note.md", &new).unwrap();
    assert_eq!(
        fs::read(d.path().join("Notes/renamed.md")).unwrap(),
        [128, 0, 2]
    );
    assert!(!d.path().join("Notes/note.md").exists());
}
#[test]
fn durable_pending_captures_binary_snapshot_and_server_namespace() {
    let r = tempfile::tempdir().unwrap();
    let d = tempfile::tempdir().unwrap();
    let s = Settings {
        server_id: Some(Uuid::new_v4()),
        diary_folder: d.path().to_str().unwrap().into(),
        ..Default::default()
    };
    let base = folder(&s).unwrap();
    fs::write(d.path().join("recording.mp3"), [255, 0, 128]).unwrap();
    let actual = read_local(&base, "recording.mp3").unwrap();
    let id = Uuid::new_v4();
    let mut m = Manifest::default();
    prepare(
        r.path(),
        &s,
        &base,
        &mut m,
        id,
        0,
        "recording.mp3".into(),
        Some(actual),
    )
    .unwrap();
    let restored = load(r.path(), &s).unwrap();
    let p = &restored.pending[&id];
    fs::write(d.path().join("recording.mp3"), b"later edit").unwrap();
    assert_eq!(fs::read(r.path().join(&p.spool)).unwrap(), [255, 0, 128]);
    assert_eq!(p.request_id, m.pending[&id].request_id);
    let other = Settings {
        server_id: Some(Uuid::new_v4()),
        ..s
    };
    assert!(load(r.path(), &other).unwrap().pending.is_empty());
}
