use super::*;
use std::{net::TcpListener, thread};
type Exchange = (&'static str, &'static str, u16, Vec<u8>);
pub(crate) fn peer(script: Vec<Exchange>) -> (String, thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut seen = Vec::new();
        for (method, path, status, mut body) in script {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let (end, length, route) = loop {
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..end]);
                    let line = header.lines().next().unwrap();
                    assert!(
                        line.starts_with(&format!("{method} {path}")),
                        "unexpected {line}"
                    );
                    let length = header
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    break (end + 4, length, line.to_string());
                }
            };
            while bytes.len() < end + length {
                let mut buf = [0; 4096];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
            }
            if let Ok(mut value) = serde_json::from_slice::<Value>(&body) {
                if value["reflect_path"] == true {
                    let uri = route.split_whitespace().nth(1).unwrap();
                    let url = Url::parse(&format!("http://mock{uri}")).unwrap();
                    value["file"]["path"] =
                        json!(url.query_pairs().find(|(k, _)| k == "path").unwrap().1);
                    body = serde_json::to_vec(&value).unwrap();
                }
            }
            seen.push((route, bytes[end..end + length].to_vec()));
            if status == 0 {
                continue;
            }
            write!(
                socket,
                "HTTP/1.1 {status} test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(&body).unwrap();
        }
        seen
    });
    (origin, handle)
}
fn json_bytes(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}
fn meta(id: Uuid, path: &str, revision: u64, bytes: &[u8]) -> Meta {
    Meta {
        id,
        path: path.into(),
        revision,
        sha256: pts_storage::hash(bytes),
        size: bytes.len() as u64,
        kind: "audio".into(),
        recording_id: None,
        deleted: false,
        updated_at: "2026-12-16T00:00:00Z".into(),
    }
}
#[test]
fn downloads_that_meet_a_local_prefix_conflict_preserve_both_files() {
    for (local_path, remote_path, choice) in [
        ("sample/note.md", "sample", "server"),
        ("sample", "sample/note.md", "local"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().to_str().unwrap().into(),
            token: "test-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        let local = dir.path().join(local_path);
        fs::create_dir_all(local.parent().unwrap()).unwrap();
        fs::write(&local, b"local").unwrap();
        let remote_meta = meta(Uuid::new_v4(), remote_path, 1, b"remote");
        let listing = (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[remote_meta]})),
        );
        let download = ("GET", "/v1/diary/assets/", 200, b"remote".to_vec());
        let (origin, handle) = peer(vec![listing.clone(), download.clone()]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        let result = run(root.path(), &s, &remote, &json!({})).unwrap();
        handle.join().unwrap();
        assert_eq!(result["conflicts"], 1);
        let conflict = load(root.path(), &s)
            .unwrap()
            .conflicts
            .into_values()
            .next()
            .unwrap();
        assert_eq!(conflict.name, local_path);
        assert_eq!(fs::read(&local).unwrap(), b"local");
        assert_eq!(
            fs::read(dir.path().join(&conflict.copy_name)).unwrap(),
            b"remote"
        );

        let id = conflict.id;
        let write_or_read = if choice == "local" {
            (
                "PUT",
                "/v1/diary/assets/",
                200,
                json_bytes(json!({"file":meta(id,"",1,b"local"),"reflect_path":true})),
            )
        } else {
            download
        };
        let (origin, handle) = peer(vec![listing, write_or_read]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        resolve(
            root.path(),
            &s,
            &remote,
            &json!({ "id": id, "choice": choice }),
        )
        .unwrap();
        handle.join().unwrap();
        let manifest = load(root.path(), &s).unwrap();
        assert!(manifest.conflicts.is_empty());
        if choice == "local" {
            let path = &manifest.entries[&id].path;
            assert!(!path.contains('/'));
            assert_eq!(fs::read(dir.path().join(path)).unwrap(), b"local");
        } else {
            assert_eq!(fs::read(dir.path().join(remote_path)).unwrap(), b"remote");
        }
        assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
            let entry = entry.unwrap();
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pts-previous-")
                && fs::read(entry.path()).unwrap() == b"local"
        }));
    }
}

#[test]
fn blocked_projections_do_not_send_or_infer_local_deletions() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut s = Settings {
        server_id: Some(Uuid::new_v4()),
        diary_folder: dir.path().to_str().unwrap().into(),
        token: "test-key".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    let parent = meta(Uuid::new_v4(), "sample", 1, b"parent");
    let child = meta(Uuid::new_v4(), "sample/note.md", 1, b"child");
    let mut m = Manifest::default();
    for remote in [&parent, &child] {
        m.entries.insert(
            remote.id,
            Entry {
                remote: remote.clone(),
                path: remote.path.clone(),
                hash: Some(remote.sha256.clone()),
            },
        );
    }
    prepare(
        root.path(),
        &s,
        &folder(&s).unwrap(),
        &mut m,
        parent.id,
        1,
        parent.path.clone(),
        None,
    )
    .unwrap();
    let request_id = m.pending[&parent.id].request_id;
    fs::create_dir(dir.path().join("sample")).unwrap();
    fs::write(dir.path().join("sample/local.md"), b"local").unwrap();
    let (origin, handle) = peer(vec![(
        "GET",
        "/v1/diary/assets",
        200,
        json_bytes(json!({"files":[parent,child],"projection_conflicts":[parent.id,child.id]})),
    )]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    let result = run(
        root.path(),
        &s,
        &remote,
        &json!({"confirm_deletions":[child.id]}),
    )
    .unwrap();
    assert_eq!(handle.join().unwrap().len(), 1);
    assert_eq!(result["sent"], 0);
    assert_eq!(result["received"], 0);
    assert_eq!(result["deletions"], json!([]));
    assert_eq!(result["projection_conflicts"].as_array().unwrap().len(), 2);
    assert_eq!(
        load(root.path(), &s).unwrap().pending[&parent.id].request_id,
        request_id
    );
    assert_eq!(
        fs::read(dir.path().join("sample/local.md")).unwrap(),
        b"local"
    );
}

#[test]
fn remote_move_and_delete_leave_room_for_a_replacement_file() {
    for deleted in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().to_str().unwrap().into(),
            token: "test-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        fs::create_dir(dir.path().join("sample")).unwrap();
        fs::write(dir.path().join("sample/old.md"), b"old bytes").unwrap();
        let original = meta(Uuid::new_v4(), "sample/old.md", 1, b"old bytes");
        let mut manifest = Manifest::default();
        manifest.entries.insert(
            original.id,
            Entry {
                path: original.path.clone(),
                hash: Some(original.sha256.clone()),
                remote: original.clone(),
            },
        );
        save(root.path(), &s, &manifest).unwrap();
        let replacement = meta(Uuid::new_v4(), "sample", 1, b"replacement");
        let mut changed = meta(
            original.id,
            if deleted { &original.path } else { "z.md" },
            2,
            b"old bytes",
        );
        changed.deleted = deleted;
        let listing = (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[replacement,changed]})),
        );
        let mut script = vec![listing.clone()];
        if !deleted {
            script.push(("GET", "/v1/diary/assets/", 200, b"old bytes".to_vec()));
        }
        script.extend([
            listing,
            ("GET", "/v1/diary/assets/", 200, b"replacement".to_vec()),
        ]);
        let (origin, handle) = peer(script);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        run(root.path(), &s, &remote, &json!({})).unwrap();
        run(root.path(), &s, &remote, &json!({})).unwrap();
        handle.join().unwrap();
        assert_eq!(fs::read(dir.path().join("sample")).unwrap(), b"replacement");
        assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
            let entry = entry.unwrap();
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pts-previous-")
                && fs::read(entry.path()).unwrap() == b"old bytes"
        }));
    }
}

#[test]
fn occupied_path_conflict_keeps_both_ids_and_resolves_by_safe_rename_or_server_copy() {
    for choice in ["local", "server"] {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().to_str().unwrap().into(),
            token: "test-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        fs::create_dir(dir.path().join("Notes")).unwrap();
        let mine = [255, 0, 1];
        let theirs = [128, 0, 2];
        let path = "Notes/collision.md";
        fs::write(dir.path().join(path), mine).unwrap();
        let base = folder(&settings).unwrap();
        let own = Uuid::new_v4();
        let occupied = meta(Uuid::new_v4(), path, 5, &theirs);
        let mut m = Manifest::default();
        prepare(
            root.path(),
            &settings,
            &base,
            &mut m,
            own,
            0,
            path.into(),
            Some(read_local(&base, path).unwrap()),
        )
        .unwrap();
        let spool = m.pending[&own].spool.clone();
        let (origin, handle) = peer(vec![
            (
                "PUT",
                "/v1/diary/assets/",
                409,
                json_bytes(json!({"error":{"code":"PATH_CONFLICT"},"current":occupied})),
            ),
            ("GET", "/v1/diary/assets/", 200, theirs.to_vec()),
        ]);
        settings.origin = origin;
        let remote = Remote::new(settings.clone()).unwrap();
        send_pending(root.path(), &settings, &remote, &base, &mut m, own).unwrap();
        handle.join().unwrap();
        assert!(m.pending.is_empty());
        assert!(m.conflicts[&own].path_conflict);
        assert_eq!(m.conflicts[&own].current.id, occupied.id);
        assert!(root.path().join(spool).exists());
        assert_eq!(fs::read(dir.path().join(path)).unwrap(), mine);
        let script = if choice == "local" {
            vec![
                (
                    "GET",
                    "/v1/diary/assets",
                    200,
                    json_bytes(json!({"files":[occupied]})),
                ),
                (
                    "PUT",
                    "/v1/diary/assets/",
                    200,
                    json_bytes(json!({"file":meta(own,"",1,&mine),"reflect_path":true})),
                ),
            ]
        } else {
            vec![
                (
                    "GET",
                    "/v1/diary/assets",
                    200,
                    json_bytes(json!({"files":[occupied]})),
                ),
                ("GET", "/v1/diary/assets/", 200, theirs.to_vec()),
            ]
        };
        let (origin, handle) = peer(script);
        settings.origin = origin;
        let remote = Remote::new(settings.clone()).unwrap();
        resolve(
            root.path(),
            &settings,
            &remote,
            &json!({"id":own,"choice":choice}),
        )
        .unwrap();
        let sent = handle.join().unwrap();
        let m = load(root.path(), &settings).unwrap();
        assert!(m.conflicts.is_empty());
        if choice == "local" {
            assert!(m.entries.contains_key(&own));
            let renamed = &m.entries[&own].path;
            assert_ne!(renamed, path);
            assert_eq!(fs::read(dir.path().join(renamed)).unwrap(), mine);
            assert!(sent[1].0.contains(&format!("/v1/diary/assets/{own}?")));
            assert!(sent[1].0.contains("base_revision=0"));
        } else {
            assert!(!m.entries.contains_key(&own));
            assert_eq!(fs::read(dir.path().join(path)).unwrap(), theirs);
        }
    }
}
#[test]
fn legacy_manifest_upgrade_keeps_uuid_frontmatter_and_avoids_duplicate_uploads() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let recording = Uuid::new_v4();
    let name = "2026-12-10-old.processed.md";
    let text = format!("---\npts_file_id: {id}\n---\n\nOld note");
    let mut settings = Settings {
        server_id: Some(Uuid::new_v4()),
        diary_folder: dir.path().to_str().unwrap().into(),
        token: "test-key".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    fs::write(dir.path().join(name), &text).unwrap();
    let old = json!({"id":id,"recording_id":recording,"kind":"processed","name":name,"revision":3,"sha256":pts_storage::hash(text.as_bytes()),"deleted":false,"updated_at":"2026-12-10T00:00:00Z"});
    let manifest = root.path().join(format!(
        "sync-diary-{}.json",
        pts_storage::hash(
            format!("{}:{}", settings.server_id.unwrap(), settings.diary_folder).as_bytes()
        )
    ));
    write_json(&manifest,&json!({"entries":{id.to_string():{"remote":old,"local_name":name,"local_hash":pts_storage::hash(text.as_bytes())}},"pending":{},"conflicts":{}})).unwrap();
    let deleted_id = Uuid::new_v4();
    let mut old_deleted = old.clone();
    old_deleted["id"] = json!(deleted_id);
    old_deleted["deleted"] = json!(true);
    old_deleted["sha256"] = json!(pts_storage::hash(&[]));
    let mut legacy_manifest: Value = read_json(&manifest).unwrap();
    legacy_manifest["entries"][deleted_id.to_string()] =
        json!({"remote":old_deleted,"local_name":name,"local_hash":null});
    write_json(&manifest, &legacy_manifest).unwrap();
    let mut tombstone = meta(
        deleted_id,
        &format!("LegacyDeleted/{deleted_id}/{name}"),
        3,
        &[],
    );
    tombstone.deleted = true;
    let asset = meta(id, name, 3, text.as_bytes());
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/files",
            200,
            json_bytes(json!({"files":[old_deleted,old]})),
        ),
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[tombstone,asset]})),
        ),
    ]);
    settings.origin = origin;
    let remote = Remote::new(settings.clone()).unwrap();
    let result = run(root.path(), &settings, &remote, &json!({})).unwrap();
    assert_eq!(result["sent"], 0);
    assert_eq!(result["received"], 0);
    assert_eq!(handle.join().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), text);
    let imported = load(root.path(), &settings).unwrap();
    assert_eq!(imported.entries.len(), 2);
    assert!(imported.entries.contains_key(&id));
    assert_eq!(imported.entries[&deleted_id].path, tombstone.path);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    let (origin, handle) = peer(vec![(
        "GET",
        "/v1/diary/assets",
        200,
        json_bytes(json!({"files":[tombstone,asset]})),
    )]);
    settings.origin = origin;
    let remote = Remote::new(settings.clone()).unwrap();
    assert_eq!(
        run(root.path(), &settings, &remote, &json!({})).unwrap()["sent"],
        0
    );
    handle.join().unwrap();
}
#[test]
fn raw_binary_roundtrip_lost_ack_conflict_rename_and_confirmed_delete() {
    let root = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut s = Settings {
        server_id: Some(Uuid::new_v4()),
        diary_folder: dir.path().to_str().unwrap().into(),
        token: "test-key".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    fs::create_dir(dir.path().join("Recordings")).unwrap();
    let original = [0, 255, 1, 128];
    fs::write(dir.path().join("Recordings/аудио.mp3"), original).unwrap();
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[]})),
        ),
        ("PUT", "/v1/diary/assets/", 0, vec![]),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    assert!(run(root.path(), &s, &remote, &json!({})).is_err());
    let lost = handle.join().unwrap();
    let pending = load(root.path(), &s).unwrap();
    let id = *pending.pending.keys().next().unwrap();
    let first = meta(id, "Recordings/аудио.mp3", 1, &original);
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[first]})),
        ),
        (
            "PUT",
            "/v1/diary/assets/",
            200,
            json_bytes(json!({"file":first})),
        ),
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[first]})),
        ),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    run(root.path(), &s, &remote, &json!({})).unwrap();
    let retry = handle.join().unwrap();
    assert_eq!(lost[1], retry[1]);
    assert_eq!(retry[1].1, original);
    assert!(load(root.path(), &s).unwrap().pending.is_empty());
    let edited = [255, 0, 9, 8];
    let server = [128, 1, 2, 3, 4];
    fs::write(dir.path().join("Recordings/аудио.mp3"), edited).unwrap();
    let second = meta(id, &first.path, 2, &server);
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[second]})),
        ),
        (
            "PUT",
            "/v1/diary/assets/",
            409,
            json_bytes(json!({"current":second})),
        ),
        ("GET", "/v1/diary/assets/", 200, server.to_vec()),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    assert_eq!(
        run(root.path(), &s, &remote, &json!({})).unwrap()["conflicts"],
        1
    );
    handle.join().unwrap();
    assert_eq!(fs::read(dir.path().join(&first.path)).unwrap(), edited);
    let c = load(root.path(), &s).unwrap().conflicts[&id].clone();
    assert_eq!(fs::read(dir.path().join(&c.copy_name)).unwrap(), server);
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[second]})),
        ),
        ("GET", "/v1/diary/assets/", 200, server.to_vec()),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    resolve(
        root.path(),
        &s,
        &remote,
        &json!({"id":id,"choice":"server"}),
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(fs::read(dir.path().join(&first.path)).unwrap(), server);
    fs::rename(
        dir.path().join(&first.path),
        dir.path().join("Recordings/renamed.mp3"),
    )
    .unwrap();
    let third = meta(id, "Recordings/renamed.mp3", 3, &server);
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[second]})),
        ),
        (
            "PUT",
            "/v1/diary/assets/",
            200,
            json_bytes(json!({"file":third})),
        ),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    assert_eq!(
        run(root.path(), &s, &remote, &json!({})).unwrap()["sent"],
        1
    );
    let sent = handle.join().unwrap();
    assert!(sent[1].0.contains("path=Recordings%2Frenamed.mp3"));
    fs::remove_file(dir.path().join(&third.path)).unwrap();
    let (origin, handle) = peer(vec![(
        "GET",
        "/v1/diary/assets",
        200,
        json_bytes(json!({"files":[third]})),
    )]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    assert_eq!(
        run(root.path(), &s, &remote, &json!({})).unwrap()["deletions"][0]["id"],
        json!(id)
    );
    handle.join().unwrap();
    let mut deleted = third.clone();
    deleted.deleted = true;
    deleted.revision = 4;
    deleted.size = 0;
    deleted.sha256 = pts_storage::hash(&[]);
    let (origin, handle) = peer(vec![
        (
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[third]})),
        ),
        (
            "PUT",
            "/v1/diary/assets/",
            200,
            json_bytes(json!({"file":deleted})),
        ),
    ]);
    s.origin = origin;
    let remote = Remote::new(s.clone()).unwrap();
    run(root.path(), &s, &remote, &json!({"confirm_deletions":[id]})).unwrap();
    let sent = handle.join().unwrap();
    assert!(sent[1].1.is_empty());
    assert!(load(root.path(), &s).unwrap().entries[&id].hash.is_none());
}
