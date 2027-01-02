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
#[path = "../../../../../tests/rust/storage/unit/agent_instructions_tests.rs"]
mod tests;
