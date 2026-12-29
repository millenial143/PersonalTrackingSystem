//! Owner-only, explicitly requested AGENTS.md integration. Task access never writes this file.
pub(crate) mod v2;

use pts_domain::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_FILE: usize = 1024 * 1024;
const MAX_TEMPLATE: usize = 64 * 1024;
const PREFIX: &str = "<!-- pts:instructions ";
const END: &str = "<!-- /pts:instructions -->";
const LEGACY_PREFIX: &str = "<!-- ltt:instructions ";
const LEGACY_END: &str = "<!-- /ltt:instructions -->";
pub use pts_domain::instruction_modules::DEFAULT_TEMPLATE;

fn db_error(error: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::StorageUnavailable, error.to_string())
}
fn file_error(error: std::io::Error) -> ApiError {
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => ErrorCode::ProjectUnavailable,
        std::io::ErrorKind::PermissionDenied => ErrorCode::ReadOnly,
        _ => ErrorCode::IoError,
    };
    ApiError::new(
        code,
        format!("Не удалось прочитать или записать AGENTS.md: {error}"),
    )
}
fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
fn template(conn: &Connection, scope: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT text FROM instruction_templates WHERE scope=?1",
        [scope],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_error)
}
fn project(conn: &Connection, id: Uuid) -> Result<(PathBuf, Project)> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT path,json FROM projects WHERE id=?1",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let (path, body) = row.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "Проект не найден"))?;
    let project: Project = serde_json::from_str(&body).map_err(db_error)?;
    Ok((PathBuf::from(path), project))
}
fn settings(conn: &Connection, project_id: Option<Uuid>) -> Result<InstructionsSettings> {
    if let Some(id) = project_id {
        project(conn, id)?;
    }
    let global = template(conn, "global")?.unwrap_or_else(|| DEFAULT_TEMPLATE.to_owned());
    let text = template(
        conn,
        &project_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "global".into()),
    )?;
    let effective = text.clone().unwrap_or(global);
    let etag = super::hash(&serde_json::to_vec(&(project_id, &text, &effective)).unwrap());
    Ok(InstructionsSettings {
        project_id,
        inherited: project_id.is_some() && text.is_none(),
        text,
        effective_text: effective,
        etag,
    })
}
fn block(project_id: Uuid, text: &str) -> String {
    let body = format!("{}\n", text.trim_end());
    format!(
        "{PREFIX}project={project_id} sha256={} -->\n{body}{END}",
        super::hash(body.as_bytes())
    )
}
struct Snapshot {
    bytes: Vec<u8>,
    metadata: Option<fs::Metadata>,
    root: fs::Metadata,
}
fn snapshot(root: &Path) -> Result<Snapshot> {
    let root_meta = fs::symlink_metadata(root).map_err(file_error)?;
    if !root_meta.is_dir()
        || root_meta.file_type().is_symlink()
        || root.canonicalize().map_err(file_error)? != root
    {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            "Папка проекта должна быть обычным каноническим каталогом",
        ));
    }
    let path = root.join("AGENTS.md");
    let metadata = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.nlink() == 2 && meta.is_file() && !meta.file_type().is_symlink() => {
            // A crash between exclusive publication and staging cleanup leaves
            // two links. Recover only the shared publisher's verified intent.
            super::database::recover_publication(&path)?;
            Some(fs::symlink_metadata(&path).map_err(file_error)?)
        }
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(file_error(e)),
    };
    let mut bytes = vec![];
    if let Some(meta) = &metadata {
        if !meta.is_file() || meta.file_type().is_symlink() || meta.nlink() != 1 {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "AGENTS.md не должен быть ссылкой или специальным файлом",
            ));
        }
        if meta.len() > MAX_FILE as u64 {
            return Err(ApiError::field("file", "AGENTS.md превышает 1 MiB"));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
            .map_err(file_error)?;
        let opened = file.metadata().map_err(file_error)?;
        if opened.dev() != meta.dev()
            || opened.ino() != meta.ino()
            || opened.nlink() != 1
            || !opened.is_file()
        {
            return Err(conflict("AGENTS.md изменился во время чтения"));
        }
        file.take(MAX_FILE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(file_error)?;
        if bytes.len() > MAX_FILE {
            return Err(ApiError::field("file", "AGENTS.md превышает 1 MiB"));
        }
    }
    std::str::from_utf8(&bytes)
        .map_err(|_| ApiError::field("file", "AGENTS.md должен содержать UTF-8 текст"))?;
    Ok(Snapshot {
        bytes,
        metadata,
        root: root_meta,
    })
}
enum Found {
    Absent,
    Exact,
    Managed {
        start: usize,
        end: usize,
        old: String,
    },
}
fn find_block(contents: &str, id: Uuid, effective: &str, recorded: Option<&str>) -> Result<Found> {
    find_block_for(contents, id, effective, recorded, &block(id, effective))
}

fn find_block_for(
    contents: &str,
    id: Uuid,
    effective: &str,
    recorded: Option<&str>,
    expected: &str,
) -> Result<Found> {
    let mut starts = contents
        .match_indices(PREFIX)
        .map(|(start, _)| (start, PREFIX, END))
        .chain(
            contents
                .match_indices(LEGACY_PREFIX)
                .map(|(start, _)| (start, LEGACY_PREFIX, LEGACY_END)),
        )
        .collect::<Vec<_>>();
    starts.sort_by_key(|(start, _, _)| *start);
    if starts.is_empty() {
        if contents.contains(END) || contents.contains(LEGACY_END) {
            return Err(conflict("Найден незавершённый служебный блок AGENTS.md"));
        }
        return Ok(
            if !effective.trim().is_empty() && contents.contains(effective.trim_end()) {
                Found::Exact
            } else {
                Found::Absent
            },
        );
    }
    if starts.len() != 1
        || contents.matches(END).count() + contents.matches(LEGACY_END).count() != 1
    {
        return Err(conflict(
            "В AGENTS.md несколько или повреждённые служебные блоки",
        ));
    }
    let (start, prefix, end_marker) = starts[0];
    let header_end = contents[start..]
        .find(" -->\n")
        .map(|offset| start + offset + 5)
        .ok_or_else(|| conflict("Повреждён заголовок блока AGENTS.md"))?;
    let end_start = contents[header_end..]
        .find(end_marker)
        .map(|offset| header_end + offset)
        .ok_or_else(|| conflict("Не найден конец блока AGENTS.md"))?;
    let header = &contents[start..header_end];
    let body = &contents[header_end..end_start];
    let expected_header = format!(
        "{prefix}project={id} sha256={} -->\n",
        super::hash(body.as_bytes())
    );
    if header != expected_header {
        return Err(conflict(
            "Служебный блок AGENTS.md изменён вручную или относится к другому проекту",
        ));
    }
    let end = end_start + end_marker.len();
    let old = &contents[start..end];
    if old == expected {
        return Ok(Found::Exact);
    }
    if recorded.is_some_and(|known| known != old) {
        return Err(conflict(
            "Служебный блок AGENTS.md изменён вручную; сохраните свои изменения перед обновлением",
        ));
    }
    Ok(Found::Managed {
        start,
        end,
        old: old.into(),
    })
}
fn recorded_block(conn: &Connection, id: Uuid) -> Result<Option<String>> {
    conn.query_row(
        "SELECT block FROM instruction_files WHERE project_id=?1",
        [id.to_string()],
        |row| row.get(0),
    )
    .optional()
    .map_err(db_error)
}
fn check_project_folder(root: &Path, id: Uuid) -> Result<()> {
    let marker = super::database::project_marker(root)?.ok_or_else(|| {
        conflict("Маркер проекта отсутствует. Подключите папку заново перед записью AGENTS.md")
    })?;
    if marker.project_id != id {
        return Err(conflict("Маркер папки относится к другому проекту"));
    }
    Ok(())
}

fn status(conn: &Connection, id: Uuid) -> Result<InstructionsStatus> {
    let cfg = settings(conn, Some(id))?;
    let (root, project) = project(conn, id)?;
    let mut result = InstructionsStatus {
        project_id: id,
        path: root.join("AGENTS.md").to_string_lossy().into(),
        status: InstructionsFileState::Missing,
        file_etag: None,
        template_etag: cfg.etag,
        message: "Инструкции ещё не добавлены".into(),
    };
    let snap = match snapshot(&root) {
        Ok(snap) => snap,
        Err(error) => {
            result.status = match error.code {
                ErrorCode::ReadOnly => InstructionsFileState::ReadOnly,
                ErrorCode::ProjectUnavailable => InstructionsFileState::Unavailable,
                _ => InstructionsFileState::Conflict,
            };
            result.message = error.message;
            return Ok(result);
        }
    };
    result.file_etag = snap.metadata.as_ref().map(|_| super::hash(&snap.bytes));
    if let Err(error) = check_project_folder(&root, id) {
        result.status = InstructionsFileState::Conflict;
        result.message = error.message;
        return Ok(result);
    }
    let found = find_block(
        std::str::from_utf8(&snap.bytes).unwrap(),
        id,
        &cfg.effective_text,
        recorded_block(conn, id)?.as_deref(),
    );
    match found {
        Ok(Found::Exact) => {
            result.status = InstructionsFileState::Current;
            result.message = "Актуальные инструкции присутствуют".into();
        }
        Err(error) => {
            result.status = InstructionsFileState::Conflict;
            result.message = error.message;
        }
        _ if project.archived_at.is_some()
            || snap.root.mode() & 0o222 == 0
            || snap
                .metadata
                .as_ref()
                .is_some_and(|m| m.mode() & 0o222 == 0) =>
        {
            result.status = InstructionsFileState::ReadOnly;
            result.message = "AGENTS.md доступен только для чтения".into();
        }
        Ok(Found::Managed { .. }) => {
            result.status = InstructionsFileState::Outdated;
            result.message = "Шаблон изменился: можно обновить только блок трекера".into();
        }
        Ok(Found::Absent) => (),
    }
    Ok(result)
}
fn publish(root: &Path, old: &Snapshot, bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_FILE {
        return Err(ApiError::field(
            "file",
            "AGENTS.md после дополнения превысит 1 MiB",
        ));
    }
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(root)
        .map_err(file_error)?;
    let directory_meta = directory.metadata().map_err(file_error)?;
    if directory_meta.dev() != old.root.dev() || directory_meta.ino() != old.root.ino() {
        return Err(conflict("Папка проекта заменена перед записью"));
    }
    let temp = std::ffi::CString::new(format!(".pts-agents-{}.tmp", Uuid::new_v4())).unwrap();
    let target = c"AGENTS.md";
    let mut created = false;
    let result = (|| {
        // Staging and replacement of existing files stay bound to this directory.
        // New-file publication uses the shared crash-recoverable publisher.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                temp.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(file_error(std::io::Error::last_os_error()));
        }
        created = true;
        // SAFETY: successful openat returned a new descriptor owned by this scope.
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(bytes).map_err(file_error)?;
        if let Some(metadata) = &old.metadata {
            file.set_permissions(fs::Permissions::from_mode(metadata.mode() & 0o777))
                .map_err(file_error)?;
        }
        file.sync_all().map_err(file_error)?;
        let current = snapshot(root)?;
        if current.root.dev() != old.root.dev()
            || current.root.ino() != old.root.ino()
            || current.bytes != old.bytes
            || current.metadata.is_some() != old.metadata.is_some()
        {
            return Err(conflict(
                "AGENTS.md изменился перед записью. Обновите статус и повторите действие",
            ));
        }
        if let (Some(a), Some(b)) = (&current.metadata, &old.metadata)
            && (a.dev() != b.dev() || a.ino() != b.ino())
        {
            return Err(conflict("AGENTS.md заменён перед записью"));
        }
        if old.metadata.is_none() {
            super::database::publish_new(
                &root.join(temp.to_str().unwrap()),
                &root.join("AGENTS.md"),
            )?;
            let published_root = fs::symlink_metadata(root).map_err(file_error)?;
            if published_root.dev() != directory_meta.dev()
                || published_root.ino() != directory_meta.ino()
            {
                return Err(conflict("Папка проекта заменена во время записи"));
            }
        } else if unsafe {
            libc::renameat(
                directory.as_raw_fd(),
                temp.as_ptr(),
                directory.as_raw_fd(),
                target.as_ptr(),
            )
        } != 0
        {
            return Err(file_error(std::io::Error::last_os_error()));
        }
        created = false;
        directory.sync_all().map_err(file_error)
    })();
    if created {
        unsafe { libc::unlinkat(directory.as_raw_fd(), temp.as_ptr(), 0) };
    }
    result
}

/// Called inside the store's database transaction; idempotency receipts belong to the store.
pub(super) fn request(conn: &Connection, method: &str, params: Value) -> Result<Value> {
    if method.starts_with("instructions.v2.") {
        return v2::request(conn, method, params);
    }
    if matches!(method, "instructions.update" | "instructions.apply") && v2::active(conn)? {
        return Err(conflict(
            "Обновите приложение для работы с модулями инструкций",
        ));
    }
    match method {
        "instructions.get" => {
            let input: InstructionsQuery = decode(params)?;
            Ok(json!(settings(conn, input.project_id)?))
        }
        "instructions.update" => {
            let input: UpdateInstructions = decode(params)?;
            let before = settings(conn, input.project_id)?;
            if before.etag != input.expected_etag {
                let mut e = conflict("Шаблон инструкций изменился");
                e.current = Some(json!(before));
                return Err(e);
            }
            if input.text.as_ref().is_some_and(|text| {
                text.trim().is_empty()
                    || text.len() > MAX_TEMPLATE
                    || text.contains(PREFIX)
                    || text.contains(END)
                    || text.contains(LEGACY_PREFIX)
                    || text.contains(LEGACY_END)
            }) {
                return Err(ApiError::field(
                    "text",
                    "Шаблон должен содержать 1..65536 байт текста без служебных маркеров PTS",
                ));
            }
            let scope = input
                .project_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| "global".into());
            if let Some(text) = input.text {
                conn.execute("INSERT INTO instruction_templates(scope,text) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET text=excluded.text", params![scope, text]).map_err(db_error)?;
            } else {
                conn.execute("DELETE FROM instruction_templates WHERE scope=?1", [scope])
                    .map_err(db_error)?;
            }
            Ok(json!(settings(conn, input.project_id)?))
        }
        "instructions.status" => {
            let input: ProjectId = decode(params)?;
            Ok(json!(status(conn, input.project_id)?))
        }
        "instructions.apply" => {
            let input: ApplyInstructions = decode(params)?;
            let cfg = settings(conn, Some(input.project_id))?;
            if cfg.etag != input.expected_template_etag {
                return Err(conflict("Шаблон изменился. Обновите статус перед записью"));
            }
            let before = status(conn, input.project_id)?;
            if matches!(before.status, InstructionsFileState::Current) {
                return Ok(json!(before));
            }
            if matches!(
                before.status,
                InstructionsFileState::Conflict
                    | InstructionsFileState::Unavailable
                    | InstructionsFileState::ReadOnly
            ) {
                return Err(ApiError::new(
                    if matches!(before.status, InstructionsFileState::Conflict) {
                        ErrorCode::Conflict
                    } else {
                        ErrorCode::ReadOnly
                    },
                    before.message,
                ));
            }
            if before.file_etag != input.expected_file_etag {
                return Err(conflict(
                    "AGENTS.md изменился. Обновите статус перед записью",
                ));
            }
            let (root, _) = project(conn, input.project_id)?;
            let snap = snapshot(&root)?;
            check_project_folder(&root, input.project_id)?;
            if snap.metadata.as_ref().map(|_| super::hash(&snap.bytes)) != input.expected_file_etag
            {
                return Err(conflict("AGENTS.md изменился во время записи"));
            }
            let contents = std::str::from_utf8(&snap.bytes).unwrap();
            let new_block = block(input.project_id, &cfg.effective_text);
            let after = match find_block(
                contents,
                input.project_id,
                &cfg.effective_text,
                recorded_block(conn, input.project_id)?.as_deref(),
            )? {
                Found::Exact => return Ok(json!(status(conn, input.project_id)?)),
                Found::Absent => format!(
                    "{contents}{}{new_block}\n",
                    if contents.is_empty() || contents.ends_with("\n\n") {
                        ""
                    } else if contents.ends_with('\n') {
                        "\n"
                    } else {
                        "\n\n"
                    }
                ),
                Found::Managed { start, end, old } => {
                    debug_assert_eq!(&contents[start..end], old);
                    format!("{}{new_block}{}", &contents[..start], &contents[end..])
                }
            };
            publish(&root, &snap, after.as_bytes())?;
            conn.execute("INSERT INTO instruction_files(project_id,block) VALUES(?1,?2) ON CONFLICT(project_id) DO UPDATE SET block=excluded.block", params![input.project_id.to_string(), new_block]).map_err(db_error)?;
            Ok(json!(status(conn, input.project_id)?))
        }
        _ => Err(ApiError::field("method", "Неизвестный метод инструкций")),
    }
}

#[cfg(test)]
mod tests {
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
        fn inspect(
            conn: &Connection,
            id: Uuid,
            intent: InstructionIntent,
        ) -> InstructionInspection {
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
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-stage2");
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
}
