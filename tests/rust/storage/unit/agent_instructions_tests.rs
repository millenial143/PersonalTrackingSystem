use super::*;
#[test]
fn legacy_managed_block_is_recognized_with_its_original_hash() {
    let id = Uuid::new_v4();
    let legacy = block(id, "Original instructions\n")
        .replace(PREFIX, LEGACY_PREFIX)
        .replace(END, LEGACY_END);
    let contents = format!("Owner text\n{legacy}\nOwner footer");
    let found = find_block(&contents, id, "Updated instructions\n", Some(&legacy)).unwrap();
    match found {
        Found::Managed { start, end, old } => {
            assert_eq!(old, legacy);
            assert_eq!(&contents[..start], "Owner text\n");
            assert_eq!(&contents[end..], "\nOwner footer");
        }
        _ => panic!("legacy block was not recognized"),
    }
    assert!(
        find_block(
            &contents.replace("Original", "Tampered"),
            id,
            "Updated",
            Some(&legacy)
        )
        .is_err()
    );
}

fn fixture() -> (tempfile::TempDir, Connection, Uuid) {
    let root = tempfile::tempdir().unwrap();
    fixture_at(root)
}
fn fixture_at(root: tempfile::TempDir) -> (tempfile::TempDir, Connection, Uuid) {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY,json TEXT,path TEXT,connected_at TEXT); CREATE TABLE instruction_templates(scope TEXT PRIMARY KEY,text TEXT NOT NULL); CREATE TABLE instruction_files(project_id TEXT PRIMARY KEY,block TEXT NOT NULL);").unwrap();
    let project = Project::new("Инструкции".into());
    fs::write(
        root.path().join(".pts-project.json"),
        serde_json::to_vec(&json!({"schema_version":1,"project_id":project.id})).unwrap(),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO projects VALUES(?1,?2,?3,'')",
        params![
            project.id.to_string(),
            serde_json::to_string(&project).unwrap(),
            root.path().to_str().unwrap()
        ],
    )
    .unwrap();
    (root, conn, project.id)
}
fn update(conn: &Connection, id: Option<Uuid>, text: Option<&str>) -> Value {
    request(conn, "instructions.update", json!({"project_id":id,"text":text,"expected_etag":settings(conn,id).unwrap().etag,"request_id":Uuid::new_v4()})).unwrap()
}
fn apply(conn: &Connection, id: Uuid) -> Result<Value> {
    let state = status(conn, id).unwrap();
    request(
        conn,
        "instructions.apply",
        json!({"project_id":id,"expected_file_etag":state.file_etag,"expected_template_etag":state.template_etag,"request_id":Uuid::new_v4()}),
    )
}
mod modules_tests {
    use super::*;
    use pts_domain::instruction_modules::*;

    fn get(conn: &Connection, id: Option<Uuid>) -> InstructionSettingsV2 {
        decode(request(conn, "instructions.v2.get", json!({"project_id":id})).unwrap()).unwrap()
    }
    fn save(
        conn: &Connection,
        before: &InstructionSettingsV2,
        value: InstructionValue,
        source: Option<&str>,
    ) -> Result<Value> {
        request(
            conn,
            "instructions.v2.save",
            json!({"project_id":before.project_id,"expected_etag":before.etag,
            "request_id":Uuid::new_v4(),"source_global_etag":source,"value":value}),
        )
    }
    fn inspect(conn: &Connection, id: Uuid, intent: InstructionIntent) -> InstructionInspection {
        decode(
            request(
                conn,
                "instructions.v2.inspect",
                json!({"project_id":id,"intent":intent}),
            )
            .unwrap(),
        )
        .unwrap()
    }
    fn publish_v2(conn: &Connection, ticket: &InstructionTicket) -> Result<Value> {
        request(
            conn,
            "instructions.v2.publish",
            json!({"request_id":Uuid::new_v4(),"ticket":ticket}),
        )
    }

    #[test]
    fn protected_bulk_is_refused_after_preview_and_direct_remains_available() {
        let (root, conn, id) = fixture();
        let path = root.path().join("AGENTS.md");
        let body = b"# Author\r\n\r\n";
        fs::write(&path, body).unwrap();
        let global = get(&conn, None);
        let intent = InstructionIntent::Bulk {
            global_etag: global.etag,
        };
        let before = inspect(&conn, id, intent.clone()).ticket.unwrap();
        let project = get(&conn, Some(id));
        save(
            &conn,
            &project,
            InstructionValue::Project {
                mode: InstructionMode::Inherit,
                own: None,
                protected: true,
            },
            None,
        )
        .unwrap();
        assert!(publish_v2(&conn, &before).is_err());
        assert_eq!(fs::read(&path).unwrap(), body);
        let protected = inspect(&conn, id, intent);
        assert!(protected.protected);
        assert_eq!(protected.status, InstructionInspectionStatus::Excluded);
        assert!(protected.ticket.is_none());
        assert!(apply(&conn, id).is_err());
        let direct = inspect(&conn, id, InstructionIntent::Direct)
            .ticket
            .unwrap();
        publish_v2(&conn, &direct).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(body));
    }

    #[test]
    fn all_off_only_clears_an_owned_span_and_preserves_a_missing_or_unmarked_file() {
        let (root, conn, id) = fixture();
        let path = root.path().join("AGENTS.md");
        let project = get(&conn, Some(id));
        let mut off = InstructionBook::from_legacy(None);
        for module in &mut off.modules {
            if let InstructionModule::Builtin { enabled, .. } = module {
                *enabled = false;
            }
        }
        let value = InstructionValue::Project {
            mode: InstructionMode::Own,
            own: Some(off.clone()),
            protected: false,
        };
        save(&conn, &project, value.clone(), None).unwrap();
        let empty = inspect(&conn, id, InstructionIntent::Direct);
        assert_eq!(empty.action, InstructionAction::None);
        publish_v2(&conn, &empty.ticket.unwrap()).unwrap();
        assert!(!path.exists());
        let unmarked = "# Author\r\n";
        fs::write(&path, unmarked).unwrap();
        publish_v2(
            &conn,
            &inspect(&conn, id, InstructionIntent::Direct)
                .ticket
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), unmarked);
        let project = get(&conn, Some(id));
        save(
            &conn,
            &project,
            InstructionValue::Project {
                mode: InstructionMode::Inherit,
                own: Some(off),
                protected: false,
            },
            None,
        )
        .unwrap();
        publish_v2(
            &conn,
            &inspect(&conn, id, InstructionIntent::Direct)
                .ticket
                .unwrap(),
        )
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{text}Owner footer\r\n")).unwrap();
        let project = get(&conn, Some(id));
        save(&conn, &project, value, None).unwrap();
        let clear = inspect(&conn, id, InstructionIntent::Direct);
        assert_eq!(clear.action, InstructionAction::Clear);
        let ticket = clear.ticket.unwrap();
        publish_v2(&conn, &ticket).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.starts_with(unmarked) && after.ends_with("Owner footer\r\n"));
        assert!(after.contains(&format!("-->\n\n{END}")));
        assert!(!after.contains("pts_get_task"));
        publish_v2(&conn, &ticket).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    }

    #[test]
    fn large_project_ipc_envelope_preserves_both_legacy_books_without_rendered_duplicates() {
        let (_root, conn, id) = fixture();
        let text = "\0".repeat(64 * 1024 - 2) + "\r\n";
        update(&conn, None, Some(&text));
        update(&conn, Some(id), Some(&text));
        fn pad(mut book: InstructionBook) -> InstructionBook {
            book.modules.push(InstructionModule::Custom {
                id: Uuid::new_v4(),
                enabled: false,
                title: "Черновик".into(),
                text: "x".into(),
            });
            let extra = MAX_BOOK - serde_json::to_vec(&book).unwrap().len();
            let Some(InstructionModule::Custom { text, .. }) = book.modules.last_mut() else {
                unreachable!()
            };
            text.push_str(&"x".repeat(extra));
            assert_eq!(serde_json::to_vec(&book).unwrap().len(), MAX_BOOK);
            book
        }
        let global = get(&conn, None);
        let InstructionValue::Global { book } = global.value.clone() else {
            unreachable!()
        };
        save(
            &conn,
            &global,
            InstructionValue::Global { book: pad(book) },
            None,
        )
        .unwrap();
        let project = get(&conn, Some(id));
        let InstructionValue::Project { own, .. } = project.value.clone() else {
            unreachable!()
        };
        save(
            &conn,
            &project,
            InstructionValue::Project {
                mode: InstructionMode::Inherit,
                own: Some(pad(own.unwrap())),
                protected: true,
            },
            None,
        )
        .unwrap();
        let cfg = get(&conn, Some(id));
        let InstructionValue::Project { mode, own, .. } = &cfg.value else {
            unreachable!()
        };
        assert_eq!(own.as_ref().unwrap().legacy(), Some(text.as_str()));
        assert_eq!(
            cfg.global.as_ref().unwrap().book.legacy(),
            Some(text.as_str())
        );
        let response = json!({"id":"request","result":cfg});
        let envelope = serde_json::to_vec(&response).unwrap();
        assert!((2 * MAX_BOOK..1024 * 1024).contains(&envelope.len()));
        let request = json!({"id":"request","method":"instructions.v2.save","params":{
            "project_id":id,"request_id":Uuid::new_v4(),"expected_database":"context",
            "expected_etag":cfg.etag,"value":{"scope":"project","mode":mode,"own":own,"protected":true}
        }});
        assert!(serde_json::to_vec(&request).unwrap().len() < 1024 * 1024);
    }
}

#[test]
fn default_template_keeps_ideas_out_of_autonomous_work() {
    assert!(DEFAULT_TEMPLATE.contains("pts.idea"));
    assert!(DEFAULT_TEMPLATE.contains("не активируйте без явного поручения пользователя"));
    assert!(DEFAULT_TEMPLATE.contains("взаимоисключающие"));
}
#[test]
fn inheritance_overrides_reset_and_stale_template_etags() {
    let (_root, conn, id) = fixture();
    let initial = settings(&conn, Some(id)).unwrap();
    assert!(initial.inherited);
    update(&conn, None, Some("Общий шаблон"));
    assert_eq!(
        settings(&conn, Some(id)).unwrap().effective_text,
        "Общий шаблон"
    );
    let stale = request(&conn,"instructions.update",json!({"project_id":id,"text":"Другое","expected_etag":initial.etag,"request_id":Uuid::new_v4()})).unwrap_err();
    assert!(matches!(stale.code, ErrorCode::Conflict));
    update(&conn, Some(id), Some("Только для проекта"));
    update(&conn, None, Some("Новый общий шаблон"));
    let own = settings(&conn, Some(id)).unwrap();
    assert!(!own.inherited);
    assert_eq!(own.effective_text, "Только для проекта");
    update(&conn, Some(id), None);
    assert_eq!(
        settings(&conn, Some(id)).unwrap().effective_text,
        "Новый общий шаблон"
    );
    update(&conn, None, None);
    assert_eq!(
        settings(&conn, None).unwrap().effective_text,
        DEFAULT_TEMPLATE
    );
}
#[test]
fn append_is_idempotent_and_updates_only_the_unchanged_owned_block() {
    let (root, conn, id) = fixture();
    let path = root.path().join("AGENTS.md");
    let prefix = "\u{feff}# Правила владельца\r\nНичего не удалять.\r\n";
    fs::write(&path, prefix).unwrap();
    update(&conn, Some(id), Some("Первый шаблон"));
    apply(&conn, id).unwrap();
    let initial = fs::read_to_string(&path).unwrap();
    assert!(initial.starts_with(prefix));
    assert_eq!(initial.matches(PREFIX).count(), 1);
    apply(&conn, id).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), initial);
    let suffix = "\n# Ещё правила пользователя\nСохранить точно.\n";
    fs::write(&path, format!("{initial}{suffix}")).unwrap();
    update(&conn, Some(id), Some("Второй шаблон"));
    assert!(matches!(
        status(&conn, id).unwrap().status,
        InstructionsFileState::Outdated
    ));
    apply(&conn, id).unwrap();
    let final_text = fs::read_to_string(path).unwrap();
    assert!(final_text.starts_with(prefix));
    assert!(final_text.ends_with(suffix));
    assert!(!final_text.contains("Первый шаблон"));
    assert!(final_text.contains("Второй шаблон"));
    assert_eq!(final_text.matches(PREFIX).count(), 1);
}
#[test]
fn existing_text_is_not_duplicated_and_manual_block_changes_are_preserved() {
    let (root, conn, id) = fixture();
    let path = root.path().join("AGENTS.md");
    update(&conn, Some(id), Some("Текст уже есть"));
    let original = "Мои правила\nТекст уже есть\nДругие правила";
    fs::write(&path, original).unwrap();
    assert!(matches!(
        status(&conn, id).unwrap().status,
        InstructionsFileState::Current
    ));
    apply(&conn, id).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    update(&conn, Some(id), Some("Новый текст"));
    apply(&conn, id).unwrap();
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("Новый текст", "Ручная правка");
    fs::write(&path, &edited).unwrap();
    assert!(matches!(
        status(&conn, id).unwrap().status,
        InstructionsFileState::Conflict
    ));
    assert!(matches!(
        apply(&conn, id).unwrap_err().code,
        ErrorCode::Conflict
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), edited);
}
#[test]
fn fresh_file_and_template_tokens_are_required_and_committed_file_can_be_retried() {
    let (root, conn, id) = fixture();
    let initial = status(&conn, id).unwrap();
    let args = json!({"project_id":id,"request_id":Uuid::new_v4(),"expected_file_etag":initial.file_etag,"expected_template_etag":initial.template_etag});
    fs::write(root.path().join("AGENTS.md"), "External write").unwrap();
    assert!(matches!(
        request(&conn, "instructions.apply", args).unwrap_err().code,
        ErrorCode::Conflict
    ));
    let state = status(&conn, id).unwrap();
    let args = json!({"project_id":id,"request_id":Uuid::new_v4(),"expected_file_etag":state.file_etag,"expected_template_etag":state.template_etag});
    request(&conn, "instructions.apply", args.clone()).unwrap();
    // Simulate file committed but database transaction/receipt rolled back.
    conn.execute("DELETE FROM instruction_files", []).unwrap();
    let before = fs::read(root.path().join("AGENTS.md")).unwrap();
    request(&conn, "instructions.apply", args.clone()).unwrap();
    assert_eq!(fs::read(root.path().join("AGENTS.md")).unwrap(), before);
    update(&conn, None, Some("Changed globally"));
    assert!(matches!(
        request(&conn, "instructions.apply", args).unwrap_err().code,
        ErrorCode::Conflict
    ));
}
#[test]
fn links_readonly_oversize_and_invalid_utf8_do_not_overwrite_files() {
    let (root, conn, id) = fixture();
    let path = root.path().join("AGENTS.md");
    let outside = root.path().join("owner.txt");
    fs::write(&outside, "Private").unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    assert!(matches!(
        status(&conn, id).unwrap().status,
        InstructionsFileState::ReadOnly
    ));
    assert!(apply(&conn, id).is_err());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "Private");
    fs::remove_file(&path).unwrap();
    fs::hard_link(&outside, &path).unwrap();
    assert!(apply(&conn, id).is_err());
    fs::remove_file(&path).unwrap();
    fs::write(&path, [0xff, 0xfe]).unwrap();
    assert!(apply(&conn, id).is_err());
    assert_eq!(fs::read(&path).unwrap(), [0xff, 0xfe]);
    fs::write(&path, vec![b'x'; MAX_FILE + 1]).unwrap();
    assert!(apply(&conn, id).is_err());
    fs::write(&path, "Read only").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(matches!(
        status(&conn, id).unwrap().status,
        InstructionsFileState::ReadOnly
    ));
    assert!(apply(&conn, id).is_err());
}

#[test]
fn hdd_publication_recovers_interrupted_link_without_duplicate_instructions() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../.local-stage2");
    fs::create_dir_all(&base).unwrap();
    let root = tempfile::tempdir_in(base.canonicalize().unwrap()).unwrap();
    let (root, conn, id) = fixture_at(root);
    let path = root.path().join("AGENTS.md");
    update(
        &conn,
        Some(id),
        Some("Инструкции для проверки восстановления"),
    );
    apply(&conn, id).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 1);
    fs::remove_file(&path).unwrap();
    let staging = root.path().join(".pts-agents-crash.tmp");
    fs::write(&staging, &bytes).unwrap();
    File::open(&staging).unwrap().sync_all().unwrap();
    super::super::database::publish_new_interrupted(&staging, &path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 2);
    conn.execute("DELETE FROM instruction_files", []).unwrap();
    assert!(matches!(
        status(&conn, id).unwrap().status,
        InstructionsFileState::Current
    ));
    assert!(!staging.exists());
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 1);
    apply(&conn, id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(fs::read_dir(root.path()).unwrap().all(|entry| {
        let name = entry.unwrap().file_name();
        name == "AGENTS.md" || name == ".pts-project.json"
    }));
}
