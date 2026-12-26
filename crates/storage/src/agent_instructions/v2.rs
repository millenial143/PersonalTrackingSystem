use super::*;
use pts_domain::instruction_modules::{self as modules, *};

pub(crate) fn active(conn: &Connection) -> Result<bool> {
    Ok(conn
        .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .map_err(db_error)?
        >= 3)
}

pub(crate) fn activate(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS instruction_books(scope TEXT PRIMARY KEY,document TEXT NOT NULL);").map_err(db_error)?;
    if !active(conn)? {
        conn.pragma_update(None, "user_version", 3)
            .map_err(db_error)?;
    }
    Ok(())
}

pub(crate) fn books(conn: &Connection) -> Result<Vec<(String, Value)>> {
    if !active(conn)? {
        return Ok(vec![]);
    }
    let mut stmt = conn
        .prepare("SELECT scope,document FROM instruction_books ORDER BY scope")
        .map_err(db_error)?;
    stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })
    .map_err(db_error)?
    .map(|row| {
        let (scope, body) = row.map_err(db_error)?;
        Ok((scope, serde_json::from_str(&body).map_err(db_error)?))
    })
    .collect()
}

fn stored(conn: &Connection, scope: &str) -> Result<Option<InstructionValue>> {
    if !active(conn)? {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT document FROM instruction_books WHERE scope=?1",
            [scope],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    raw.map(|raw| {
        let doc = serde_json::from_str::<TemplateRecord>(&raw).map_err(db_error)?;
        let TemplateRecord::Structured { value, .. } = doc else {
            return Err(conflict("Повреждена книга инструкций"));
        };
        Ok(value)
    })
    .transpose()
}

pub(crate) fn remove(conn: &Connection, scope: &str) -> Result<()> {
    if active(conn)? {
        conn.execute("DELETE FROM instruction_books WHERE scope=?1", [scope])
            .map_err(db_error)?;
    }
    conn.execute("DELETE FROM instruction_templates WHERE scope=?1", [scope])
        .map_err(db_error)?;
    Ok(())
}

pub(crate) fn import(conn: &Connection, scope: &str, doc: &TemplateRecord) -> Result<()> {
    validate_for_scope(scope, doc)?;
    match doc {
        TemplateRecord::Legacy { text } => {
            if stored(conn, scope)?.is_some() {
                return Err(conflict(
                    "Книгу инструкций нельзя заменить старым текстовым шаблоном",
                ));
            }
            conn.execute("INSERT INTO instruction_templates(scope,text) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET text=excluded.text",params![scope,text]).map_err(db_error)?;
        }
        TemplateRecord::Structured { .. } => {
            activate(conn)?;
            conn.execute("DELETE FROM instruction_templates WHERE scope=?1", [scope])
                .map_err(db_error)?;
            conn.execute("INSERT INTO instruction_books(scope,document) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET document=excluded.document",
                params![scope,serde_json::to_string(doc).map_err(db_error)?]).map_err(db_error)?;
        }
    }
    Ok(())
}

fn global(conn: &Connection) -> Result<GlobalInstructionBook> {
    let book = match stored(conn, "global")? {
        Some(InstructionValue::Global { book }) => book,
        Some(_) => return Err(conflict("Повреждена общая книга инструкций")),
        None => InstructionBook::from_legacy(template(conn, "global")?),
    };
    let etag = crate::hash(&serde_json::to_vec(&book).map_err(db_error)?);
    Ok(GlobalInstructionBook { etag, book })
}

fn config(conn: &Connection, id: Option<Uuid>) -> Result<InstructionSettingsV2> {
    let global = global(conn)?;
    let Some(id) = id else {
        return Ok(InstructionSettingsV2 {
            project_id: None,
            etag: global.etag,
            value: InstructionValue::Global { book: global.book },
            global: None,
            builtins: modules::builtins(),
        });
    };
    project(conn, id)?;
    let value = match stored(conn, &id.to_string())? {
        Some(value) => value,
        None => {
            let own = template(conn, &id.to_string())?
                .map(|text| InstructionBook::from_legacy(Some(text)));
            let mode = if own.is_some() {
                InstructionMode::Own
            } else {
                InstructionMode::Inherit
            };
            InstructionValue::Project {
                mode,
                own,
                protected: false,
            }
        }
    };
    let inherit = matches!(
        value,
        InstructionValue::Project {
            mode: InstructionMode::Inherit,
            ..
        }
    );
    let etag = crate::hash(
        &serde_json::to_vec(&(id, &value, inherit.then_some(&global.etag))).map_err(db_error)?,
    );
    Ok(InstructionSettingsV2 {
        project_id: Some(id),
        etag,
        value,
        global: Some(global),
        builtins: modules::builtins(),
    })
}

fn book(value: &InstructionValue) -> Option<&InstructionBook> {
    match value {
        InstructionValue::Global { book } => Some(book),
        InstructionValue::Project { own, .. } => own.as_ref(),
    }
}

fn save(conn: &Connection, input: SaveInstructionsV2) -> Result<Value> {
    let before = config(conn, input.project_id)?;
    if input.expected_etag != before.etag {
        let mut error = conflict("Настройки инструкций изменились");
        error.current = Some(json!(before));
        return Err(error);
    }
    let scope = input
        .project_id
        .map_or_else(|| "global".into(), |id| id.to_string());
    let source = if let Some(etag) = input.source_global_etag {
        let current = before
            .global
            .as_ref()
            .filter(|global| global.etag == etag)
            .ok_or_else(|| conflict("Общая книга изменилась. Выберите модуль заново"))?;
        Some(&current.book)
    } else {
        None
    };
    if let Some(new_text) = book(&input.value).and_then(InstructionBook::legacy)
        && book(&before.value).and_then(InstructionBook::legacy) != Some(new_text)
        && source.and_then(InstructionBook::legacy) != Some(new_text)
    {
        return Err(ApiError::field(
            "book",
            "Старый текст нельзя создавать или изменять как модуль совместимости",
        ));
    }
    if let Some(changed) = book(&input.value).filter(|next| book(&before.value) != Some(*next)) {
        changed.render()?;
    }
    let doc = TemplateRecord::Structured {
        format: InstructionFormat::ModulesV1,
        value: input.value,
    };
    import(conn, &scope, &doc)?;
    Ok(json!(config(conn, input.project_id)?))
}

fn unresolved(conn: &Connection, id: Uuid) -> Result<bool> {
    let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sync_conflicts')",[],|row|row.get(0)).map_err(db_error)?;
    if !exists {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_conflicts WHERE kind='template' AND id IN ('global',?1))",
        [id.to_string()],
        |row| row.get(0),
    )
    .map_err(db_error)
}

fn exact_block(id: Uuid, text: &str) -> String {
    let body = if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    };
    format!(
        "{PREFIX}project={id} sha256={} -->\n{body}{END}",
        crate::hash(body.as_bytes())
    )
}

struct Inspected {
    result: InstructionInspection,
    snapshot: Option<Snapshot>,
    replacement: Option<String>,
    controlled: String,
    root: PathBuf,
}

fn inspect(conn: &Connection, id: Uuid, intent: InstructionIntent) -> Result<Inspected> {
    use InstructionInspectionStatus as State;
    let cfg = config(conn, Some(id))?;
    let (root, project) = project(conn, id)?;
    let InstructionValue::Project {
        mode,
        own,
        protected,
    } = &cfg.value
    else {
        unreachable!()
    };
    let global = cfg.global.as_ref().expect("project global");
    let mut out = Inspected {
        root,
        snapshot: None,
        replacement: None,
        controlled: String::new(),
        result: InstructionInspection {
            project_id: id,
            path: String::new(),
            status: State::Excluded,
            message: String::new(),
            protected: *protected,
            action: InstructionAction::None,
            ticket: None,
        },
    };
    out.result.path = out.root.join("AGENTS.md").to_string_lossy().into();
    if let InstructionIntent::Bulk { global_etag } = &intent {
        if *protected || *mode == InstructionMode::Own || *global_etag != global.etag {
            out.result.message = if *protected {
                "AGENTS.md проекта защищён от общих изменений"
            } else if *mode == InstructionMode::Own {
                "У проекта собственная книга инструкций"
            } else {
                "Общая книга изменилась. Откройте список заново"
            }
            .into();
            return Ok(out);
        }
    }
    if unresolved(conn, id)? {
        out.result.status = State::Conflict;
        out.result.message = "Сначала разрешите конфликт синхронизации инструкций".into();
        return Ok(out);
    }
    let book = if *mode == InstructionMode::Inherit {
        &global.book
    } else {
        own.as_ref()
            .ok_or_else(|| conflict("Собственная книга отсутствует"))?
    };
    let effective = match book.render() {
        Ok(text) => text,
        Err(error) => {
            out.result.status = State::Conflict;
            out.result.message = error.message;
            return Ok(out);
        }
    };
    let snap = match snapshot(&out.root) {
        Ok(snap) => snap,
        Err(error) => {
            out.result.status = match error.code {
                ErrorCode::ReadOnly => State::ReadOnly,
                ErrorCode::ProjectUnavailable => State::Unavailable,
                _ => State::Conflict,
            };
            out.result.message = error.message;
            return Ok(out);
        }
    };
    if let Err(error) = check_project_folder(&out.root, id) {
        out.result.status = State::Conflict;
        out.result.message = error.message;
        return Ok(out);
    }
    let controlled = exact_block(id, &effective);
    let contents = std::str::from_utf8(&snap.bytes).expect("validated UTF-8");
    let found = match find_block_for(
        contents,
        id,
        &effective,
        recorded_block(conn, id)?.as_deref(),
        &controlled,
    ) {
        Ok(found) => found,
        Err(error) => {
            out.result.status = State::Conflict;
            out.result.message = error.message;
            return Ok(out);
        }
    };
    let (state, action, replacement, message) = match found {
        Found::Exact => (
            State::Current,
            InstructionAction::None,
            None,
            "Инструкции актуальны",
        ),
        Found::Absent if effective.is_empty() => (
            State::Current,
            InstructionAction::None,
            None,
            "Нет выбранных модулей",
        ),
        _ if project.archived_at.is_some()
            || snap.root.mode() & 0o222 == 0
            || snap
                .metadata
                .as_ref()
                .is_some_and(|meta| meta.mode() & 0o222 == 0) =>
        {
            (
                State::ReadOnly,
                InstructionAction::None,
                None,
                "AGENTS.md доступен только для чтения",
            )
        }
        Found::Absent => {
            let separator = if contents.is_empty() || contents.ends_with("\n\n") {
                ""
            } else if contents.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            (
                State::Missing,
                InstructionAction::Write,
                Some(format!("{contents}{separator}{controlled}\n")),
                "Можно добавить инструкции",
            )
        }
        Found::Managed { start, end, .. } => {
            let action = if effective.is_empty() {
                InstructionAction::Clear
            } else {
                InstructionAction::Write
            };
            (
                State::Outdated,
                action,
                Some(format!(
                    "{}{controlled}{}",
                    &contents[..start],
                    &contents[end..]
                )),
                "Доступно изменение блока инструкций",
            )
        }
    };
    out.result.status = state;
    out.result.action = action;
    out.result.message = message.into();
    if matches!(state, State::Missing | State::Outdated | State::Current) {
        out.result.ticket = Some(InstructionTicket {
            project_id: id,
            intent,
            template_etag: cfg.etag,
            file_etag: snap.metadata.as_ref().map(|_| crate::hash(&snap.bytes)),
        });
    }
    out.controlled = controlled;
    out.snapshot = Some(snap);
    out.replacement = replacement;
    Ok(out)
}

fn apply(conn: &Connection, ticket: InstructionTicket) -> Result<Value> {
    let checked = inspect(conn, ticket.project_id, ticket.intent.clone())?;
    let refreshed = checked
        .result
        .ticket
        .as_ref()
        .ok_or_else(|| conflict(&checked.result.message))?;
    if refreshed.template_etag != ticket.template_etag {
        return Err(conflict(
            "Настройки инструкций изменились. Проверьте проект заново",
        ));
    }
    let snap = checked.snapshot.as_ref().expect("observed file");
    if let Some(replacement) = checked.replacement {
        if refreshed.file_etag != ticket.file_etag {
            return Err(conflict("AGENTS.md изменился. Проверьте проект заново"));
        }
        check_project_folder(&checked.root, ticket.project_id)?;
        publish(&checked.root, snap, replacement.as_bytes())?;
    } else if !std::str::from_utf8(&snap.bytes)
        .expect("valid UTF-8")
        .contains(&checked.controlled)
    {
        return Ok(json!(checked.result));
    }
    conn.execute("INSERT INTO instruction_files(project_id,block) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET block=excluded.block",
        params![ticket.project_id.to_string(),checked.controlled]).map_err(db_error)?;
    Ok(json!(
        inspect(conn, ticket.project_id, ticket.intent)?.result
    ))
}

pub(super) fn request(conn: &Connection, method: &str, params: Value) -> Result<Value> {
    match method {
        "instructions.v2.get" => Ok(json!(config(
            conn,
            decode::<InstructionsQuery>(params)?.project_id
        )?)),
        "instructions.v2.preview" => {
            let input: PreviewInstructionsV2 = decode(params)?;
            input.book.validate()?;
            Ok(json!(match input.book.render() {
                Ok(text) => InstructionPreview {
                    text: Some(text),
                    error: None
                },
                Err(error) => InstructionPreview {
                    text: None,
                    error: Some(error.message)
                },
            }))
        }
        "instructions.v2.save" => save(conn, decode(params)?),
        "instructions.v2.inspect" => {
            let input: InspectInstructionsV2 = decode(params)?;
            Ok(json!(inspect(conn, input.project_id, input.intent)?.result))
        }
        "instructions.v2.publish" => apply(conn, decode::<PublishInstructionsV2>(params)?.ticket),
        _ => Err(ApiError::field("method", "Неизвестный метод инструкций")),
    }
}
