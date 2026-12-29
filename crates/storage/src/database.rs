use super::*;
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    time::Duration,
};
const APPLICATION_ID: i64 = 0x50545331;
const LEGACY_APPLICATION_ID: i64 = 0x4c545431;
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Locator {
    schema_version: u32,
    database_id: Uuid,
    path: PathBuf,
    #[serde(default)]
    completed_operations: Vec<Uuid>,
}
pub(super) fn io(error: std::io::Error) -> ApiError {
    let code = match error.raw_os_error() {
        Some(libc::ENOENT) => ErrorCode::NotFound,
        Some(libc::ENOSPC) => ErrorCode::DiskFull,
        Some(libc::EACCES | libc::EROFS | libc::EPERM) => ErrorCode::ReadOnly,
        _ => ErrorCode::IoError,
    };
    ApiError::new(code, format!("Файловая операция: {error}"))
}
pub(super) fn sql(error: rusqlite::Error) -> ApiError {
    let code = match &error {
        rusqlite::Error::SqliteFailure(e, _) => match e.code {
            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked => {
                ErrorCode::Busy
            }
            rusqlite::ErrorCode::ReadOnly => ErrorCode::ReadOnly,
            rusqlite::ErrorCode::DiskFull => ErrorCode::DiskFull,
            rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase => {
                ErrorCode::RecoveryRequired
            }
            _ => ErrorCode::StorageUnavailable,
        },
        _ => ErrorCode::StorageUnavailable,
    };
    ApiError::new(code, format!("SQLite: {error}"))
}
pub(super) fn directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(io)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            "Требуется обычная папка, не симлинк",
        ));
    }
    Ok(())
}
fn safe_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(io)?;
    let mut meta = file.metadata().map_err(io)?;
    if meta.is_file() && meta.nlink() == 2 && meta.uid() == unsafe { libc::getuid() } {
        recover_publication(path)?;
        meta = file.metadata().map_err(io)?;
    }
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::getuid() } {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            "Небезопасный файл базы или настроек",
        ));
    }
    Ok(file)
}
pub(super) fn read_text(path: &Path, limit: usize) -> Result<String> {
    let file = safe_file(path)?;
    if file.metadata().map_err(io)?.len() > limit as u64 {
        return Err(ApiError::field("file", "Превышен размер файла"));
    }
    let mut text = String::new();
    file.take(limit as u64 + 1)
        .read_to_string(&mut text)
        .map_err(io)?;
    if text.len() > limit {
        return Err(ApiError::field("file", "Превышен размер файла"));
    }
    Ok(text)
}
pub(super) fn installation_lock(root: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(root.join("tracker.lock"))
        .map_err(io)?;
    let meta = file.metadata().map_err(io)?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(ApiError::new(ErrorCode::ReadOnly, "Небезопасный lock"));
    }
    file.lock().map_err(io)?;
    Ok(file)
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| ApiError::field("path", "Нет родительской папки"))?;
    directory(parent)?;
    if path.exists() {
        safe_file(path)?;
    }
    let temporary = parent.join(format!(".pts-{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(io)?;
        f.write_all(bytes).map_err(io)?;
        f.sync_all().map_err(io)?;
        fs::rename(&temporary, path).map_err(io)?;
        File::open(parent).map_err(io)?.sync_all().map_err(io)
    })();
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
// Publish one complete file without an overwrite or a two-hardlink crash window.
// Some FUSE filesystems lack renameat2. Their fallback records the exact owned
// inode before linking, so interrupted publication is recoverable without
// accepting arbitrary hardlinks or replacing another file.
pub(super) fn publish_new(staging: &Path, target: &Path) -> Result<()> {
    let source = CString::new(staging.as_os_str().as_bytes())
        .map_err(|_| ApiError::field("path", "Путь содержит NUL"))?;
    let destination = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| ApiError::field("path", "Путь содержит NUL"))?;
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EEXIST) => Err(ApiError::new(
            ErrorCode::Conflict,
            "Целевой файл уже существует",
        )),
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) => publish_link(staging, target),
        _ => Err(io(error)),
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationIntent {
    source: PathBuf,
    target: PathBuf,
    device: u64,
    inode: u64,
}
fn publication_intent(staging: &Path, target: &Path) -> Result<PathBuf> {
    let parent = target
        .parent()
        .ok_or_else(|| ApiError::field("path", "Нет родительской папки"))?;
    if staging.parent() != Some(parent)
        || !staging
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .starts_with(".pts-")
    {
        return Err(ApiError::field(
            "path",
            "Временный файл должен находиться рядом с целевым",
        ));
    }
    let meta = safe_file(staging)?.metadata().map_err(io)?;
    let intent = PublicationIntent {
        source: staging.to_owned(),
        target: target.to_owned(),
        device: meta.dev(),
        inode: meta.ino(),
    };
    let path = parent.join(format!(".pts-publish-{}.json", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(io)?;
    file.write_all(&serde_json::to_vec(&intent).unwrap())
        .map_err(io)?;
    file.sync_all().map_err(io)?;
    File::open(parent).map_err(io)?.sync_all().map_err(io)?;
    Ok(path)
}
fn publish_link(staging: &Path, target: &Path) -> Result<()> {
    let intent = publication_intent(staging, target)?;
    if let Err(error) = fs::hard_link(staging, target) {
        let _ = fs::remove_file(intent);
        return if error.kind() == std::io::ErrorKind::AlreadyExists {
            Err(ApiError::new(
                ErrorCode::Conflict,
                "Целевой файл уже существует",
            ))
        } else {
            Err(io(error))
        };
    }
    recover_publication(target)
}
#[cfg(test)]
pub(super) fn publish_new_interrupted(staging: &Path, target: &Path) -> Result<()> {
    publication_intent(staging, target)?;
    fs::hard_link(staging, target).map_err(io)
}
pub(super) fn recover_publication(target: &Path) -> Result<()> {
    let target_meta = fs::symlink_metadata(target).map_err(io)?;
    if !target_meta.is_file()
        || target_meta.file_type().is_symlink()
        || target_meta.nlink() != 2
        || target_meta.uid() != unsafe { libc::getuid() }
    {
        return Ok(());
    }
    let parent = target
        .parent()
        .ok_or_else(|| ApiError::field("path", "Нет родительской папки"))?;
    for entry in fs::read_dir(parent).map_err(io)? {
        let entry = entry.map_err(io)?;
        if !(entry
            .file_name()
            .to_string_lossy()
            .starts_with(".pts-publish-")
            || entry
                .file_name()
                .to_string_lossy()
                .starts_with(".ltt-publish-"))
        {
            continue;
        }
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(entry.path())
        else {
            continue;
        };
        let meta = file.metadata().map_err(io)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::getuid() }
            || meta.len() > 16384
        {
            continue;
        }
        let Ok(intent) = serde_json::from_reader::<_, PublicationIntent>(file.take(16384)) else {
            continue;
        };
        if intent.target != target
            || intent.source == target
            || intent.source.parent() != Some(parent)
            || !(intent
                .source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with(".pts-")
                || intent
                    .source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .starts_with(".ltt-"))
            || intent.device != target_meta.dev()
            || intent.inode != target_meta.ino()
        {
            continue;
        }
        let Ok(source_meta) = fs::symlink_metadata(&intent.source) else {
            continue;
        };
        if !source_meta.is_file()
            || source_meta.file_type().is_symlink()
            || source_meta.dev() != target_meta.dev()
            || source_meta.ino() != target_meta.ino()
        {
            continue;
        }
        // Make the destination durable before removing the source name.
        File::open(parent).map_err(io)?.sync_all().map_err(io)?;
        fs::remove_file(&intent.source).map_err(io)?;
        File::open(parent).map_err(io)?.sync_all().map_err(io)?;
        fs::remove_file(entry.path()).map_err(io)?;
        File::open(parent).map_err(io)?.sync_all().map_err(io)?;
        return Ok(());
    }
    Err(ApiError::new(
        ErrorCode::ReadOnly,
        "Небезопасный hardlink без подтверждённой операции публикации",
    ))
}
fn new_path(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(ApiError::field(
            "path",
            "Нужен абсолютный путь к файлу базы",
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| ApiError::field("path", "Неверный путь"))?;
    directory(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| ApiError::field("path", "Нужен файл"))?;
    let target = parent.canonicalize().map_err(io)?.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Файл уже существует; выберите новое имя",
        ));
    }
    Ok(target)
}
fn reserve(path: &Path) -> Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(io)?
        .sync_all()
        .map_err(io)
}
fn connect(path: &Path) -> Result<Connection> {
    let pinned = safe_file(path)?;
    let before = pinned.metadata().map_err(io)?;
    let mode = if before.permissions().mode() & 0o222 == 0 {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let conn = Connection::open_with_flags(path, mode | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(sql)?;
    let after = fs::symlink_metadata(path).map_err(io)?;
    if before.dev() != after.dev() || before.ino() != after.ino() || after.file_type().is_symlink()
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Файл базы изменился при открытии",
        ));
    }
    conn.busy_timeout(Duration::from_secs(3)).map_err(sql)?;
    conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
        .map_err(sql)?;
    Ok(conn)
}
fn verify(conn: &Connection, path: &Path) -> Result<Locator> {
    let application: i64 = conn
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .map_err(sql)?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(sql)?;
    if application != APPLICATION_ID && application != LEGACY_APPLICATION_ID {
        return Err(ApiError::new(
            ErrorCode::RecoveryRequired,
            "Это не база Personal Tracking System",
        ));
    }
    if !matches!(version, 1..=3) {
        return Err(ApiError::new(
            ErrorCode::UnsupportedSchema,
            "Версия базы не поддерживается",
        ));
    }
    if version == 3 {
        conn.prepare("SELECT scope,document FROM instruction_books LIMIT 0")
            .map_err(sql)?;
    }
    let health: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(sql)?;
    if health != "ok" {
        return Err(ApiError::new(
            ErrorCode::RecoveryRequired,
            "База повреждена",
        ));
    }
    let active_code: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type IN ('trigger','view')",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if active_code != 0 {
        return Err(ApiError::new(
            ErrorCode::RecoveryRequired,
            "Неизвестные исполняемые объекты в базе",
        ));
    }
    let id: String = conn
        .query_row(
            "SELECT value FROM metadata WHERE key='database_id'",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let database_id = Uuid::parse_str(&id)
        .map_err(|_| ApiError::new(ErrorCode::RecoveryRequired, "Некорректный ID базы"))?;
    let personal: String = conn
        .query_row(
            "SELECT value FROM metadata WHERE key='personal_project_id'",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM projects WHERE id=?1",
            [personal],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if count != 1 {
        return Err(ApiError::new(
            ErrorCode::RecoveryRequired,
            "Нет личного проекта",
        ));
    }
    // Validate required tables now, before changing the active locator.
    for query in [
        "SELECT id,json,etag,project_id FROM tasks LIMIT 0",
        "SELECT project_id,ids FROM orders LIMIT 0",
        "SELECT caller,method,request_id,payload,result FROM receipts LIMIT 0",
        "SELECT scope,text FROM instruction_templates LIMIT 0",
        "SELECT project_id,block FROM instruction_files LIMIT 0",
        "SELECT project_id,reason FROM pending_imports LIMIT 0",
    ] {
        conn.prepare(query).map_err(sql)?;
    }
    Ok(Locator {
        schema_version: 1,
        database_id,
        path: path.to_owned(),
        completed_operations: vec![],
    })
}
fn locator(root: &Path) -> Result<Option<Locator>> {
    let path = root.join("active-database.json");
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let selected: Locator = parse(&read_text(&path, 4 * 1024 * 1024)?)?;
            if selected.schema_version != 1 || !selected.path.is_absolute() {
                return Err(ApiError::new(
                    ErrorCode::RecoveryRequired,
                    "Некорректный указатель активной базы",
                ));
            }
            Ok(Some(selected))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(e)),
    }
}
fn select(root: &Path, locator: &Locator) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(locator).unwrap();
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(ApiError::new(
            ErrorCode::RecoveryRequired,
            "История переключений базы превышает 4 MiB",
        ));
    }
    atomic(&root.join("active-database.json"), &bytes)
}
fn info(locator: &Locator, available: bool, message: Option<String>) -> Value {
    let context =
        hash(format!("{}:{}", locator.database_id, locator.path.to_string_lossy()).as_bytes());
    json!({"database_id":locator.database_id,"path":locator.path,"schema_version":1,"context":context,"available":available,"message":message})
}
pub fn database_info(root: &Path) -> Result<Value> {
    let _guard = installation_lock(root)?;
    database_info_locked(root)
}

pub(super) fn database_info_locked(root: &Path) -> Result<Value> {
    let selected = match locator(root)? {
        Some(v) => v,
        None => {
            let (_, v) = initialize(root)?;
            v
        }
    };
    match connect(&selected.path).and_then(|conn| verify(&conn, &selected.path)) {
        Ok(actual) if actual.database_id == selected.database_id => Ok(info(&selected, true, None)),
        Ok(_) => Ok(info(
            &selected,
            false,
            Some("ID выбранного файла изменился".into()),
        )),
        Err(error) => Ok(info(&selected, false, Some(error.message))),
    }
}
pub fn active_database_id(root: &Path) -> Result<Uuid> {
    let _guard = installation_lock(root)?;
    let (_, selected) = selected(root)?;
    Ok(selected.database_id)
}
pub(super) fn selected(root: &Path) -> Result<(Connection, Locator)> {
    let selected = match locator(root)? {
        Some(v) => v,
        None => return initialize(root),
    };
    let connection = connect(&selected.path)?;
    let actual = verify(&connection, &selected.path)?;
    if actual.database_id != selected.database_id {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "ID выбранной базы изменился; откройте файл явно",
        ));
    }
    Ok((connection, actual))
}
fn schema(conn: &Connection, id: Uuid, personal: Uuid) -> Result<()> {
    conn.execute_batch("PRAGMA application_id=1347703601; PRAGMA user_version=1; PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;
        CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        CREATE TABLE projects(id TEXT PRIMARY KEY,json TEXT NOT NULL,path TEXT NOT NULL,connected_at TEXT NOT NULL);
        CREATE TABLE tasks(project_id TEXT NOT NULL REFERENCES projects(id),id TEXT NOT NULL,json TEXT NOT NULL,etag TEXT NOT NULL,PRIMARY KEY(project_id,id));
        CREATE TABLE orders(project_id TEXT PRIMARY KEY REFERENCES projects(id),ids TEXT NOT NULL);
        CREATE TABLE receipts(caller TEXT NOT NULL,method TEXT NOT NULL,request_id TEXT NOT NULL,payload TEXT NOT NULL,result TEXT NOT NULL,PRIMARY KEY(caller,method,request_id));
        CREATE TABLE legacy_receipts(key TEXT PRIMARY KEY,payload TEXT NOT NULL,result TEXT NOT NULL);
        CREATE TABLE instruction_templates(scope TEXT PRIMARY KEY,text TEXT NOT NULL);
        CREATE TABLE instruction_files(project_id TEXT PRIMARY KEY,block TEXT NOT NULL);
        CREATE TABLE pending_imports(project_id TEXT PRIMARY KEY REFERENCES projects(id),reason TEXT NOT NULL);").map_err(sql)?;
    conn.execute(
        "INSERT INTO metadata(key,value) VALUES('database_id',?1),('personal_project_id',?2)",
        params![id.to_string(), personal.to_string()],
    )
    .map_err(sql)?;
    Ok(())
}
pub(super) fn restore_from_records(
    requested: &Path,
    id: Uuid,
    personal: Uuid,
    populate: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    let target = new_path(requested)?;
    let staging = target
        .parent()
        .unwrap()
        .join(format!(".pts-restore-{}.sqlite3", Uuid::new_v4()));
    let result = (|| {
        reserve(&staging)?;
        let mut connection = connect(&staging)?;
        schema(&connection, id, personal)?;
        let transaction = connection.transaction().map_err(sql)?;
        populate(&transaction)?;
        transaction.commit().map_err(sql)?;
        verify(&connection, &staging)?;
        drop(connection);
        File::open(&staging).map_err(io)?.sync_all().map_err(io)?;
        publish_new(&staging, &target)?;
        File::open(target.parent().unwrap())
            .map_err(io)?
            .sync_all()
            .map_err(io)
    })();
    if staging.exists() {
        let _ = fs::remove_file(&staging);
    }
    result
}

fn fresh(path: &Path, identity: Option<Uuid>, operation: Option<Uuid>) -> Result<Locator> {
    reserve(path)?;
    let result = (|| {
        let mut conn = connect(path)?;
        let id = identity.unwrap_or_else(Uuid::new_v4);
        let personal = Project::new("Личное".into());
        schema(&conn, id, personal.id)?;
        let tx = conn.transaction().map_err(sql)?;
        tx.execute(
            "INSERT INTO projects(id,json,path,connected_at) VALUES(?1,?2,'',?3)",
            params![
                personal.id.to_string(),
                encode(&personal)?,
                personal.created_at
            ],
        )
        .map_err(sql)?;
        if let Some(operation) = operation {
            tx.execute(
                "INSERT INTO metadata(key,value) VALUES('export_operation_id',?1)",
                [operation.to_string()],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
        verify(&conn, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}
fn initialize(root: &Path) -> Result<(Connection, Locator)> {
    let path = root.join("tasks.sqlite3");
    let selected = if path.exists() {
        let conn = connect(&path)?;
        verify(&conn, &path)?
    } else if root.join("registry.json").exists() {
        migrate(root, &path)?
    } else {
        fresh(&path, None, None)?
    };
    select(root, &selected)?;
    let connection = connect(&path)?;
    Ok((connection, selected))
}
#[derive(Clone, Serialize, Deserialize)]
struct OperationReceipt {
    method: String,
    params: Value,
    result: Value,
    before_context: Option<String>,
    target: Locator,
    staging: PathBuf,
}
pub(super) fn request(root: &Path, method: &str, params: Value) -> Result<Value> {
    if method == "database.get" {
        let _: Empty = decode(params)?;
        return database_info_locked(root);
    }
    if !matches!(
        method,
        "database.create" | "database.open" | "database.export"
    ) {
        return Err(ApiError::field("method", "Неизвестная операция базы"));
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        path: String,
        request_id: Uuid,
        #[serde(default)]
        expected_database_id: Option<Uuid>,
        #[serde(default)]
        expected_database: Option<String>,
    }
    let input: Input = decode(params.clone())?;
    if method == "database.export" && locator(root)?.is_none() {
        initialize(root)?;
    }
    let receipts_path = root.join("database-operations.json");
    let mut receipts: HashMap<String, OperationReceipt> = if receipts_path.exists() {
        parse(&read_text(&receipts_path, 4 * 1024 * 1024)?)?
    } else {
        HashMap::new()
    };
    let pointer = root.join("active-database.json");
    let mut damaged_pointer = None;
    let current = match locator(root) {
        Ok(current) => current,
        Err(error)
            if matches!(method, "database.open" | "database.create")
                && input.expected_database.is_none()
                && input.expected_database_id.is_none() =>
        {
            let file = safe_file(&pointer)?;
            if file.metadata().map_err(io)?.len() > 4 * 1024 * 1024 {
                return Err(error);
            }
            let mut raw = Vec::new();
            file.take(4 * 1024 * 1024 + 1)
                .read_to_end(&mut raw)
                .map_err(io)?;
            if raw.len() > 4 * 1024 * 1024 {
                return Err(error);
            }
            damaged_pointer = Some(raw);
            None
        }
        Err(error) => return Err(error),
    };
    let current_context = current
        .as_ref()
        .and_then(|v| info(v, true, None)["context"].as_str().map(str::to_owned));
    let operation = if let Some(old) = receipts.get(&input.request_id.to_string()) {
        if old.method != method || old.params != params {
            return Err(ApiError::new(
                ErrorCode::IdempotencyMismatch,
                "request_id уже использован",
            ));
        }
        if current
            .as_ref()
            .is_some_and(|v| v.completed_operations.contains(&input.request_id))
        {
            return Ok(old.result.clone());
        }
        if old.before_context != current_context {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Активная база изменилась после незавершённой операции",
            ));
        }
        old.clone()
    } else {
        if let Some(expected) = input.expected_database_id
            && current.as_ref().is_some_and(|v| v.database_id != expected)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Активная база изменилась",
            ));
        }
        if let Some(expected) = &input.expected_database
            && current_context.as_ref() != Some(expected)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Активная база изменилась. Обновите список",
            ));
        }
        let target_path = if method == "database.open" {
            let path = Path::new(&input.path);
            if !path.is_absolute() {
                return Err(ApiError::field("path", "Нужен абсолютный путь"));
            }
            safe_file(path)?;
            path.canonicalize().map_err(io)?
        } else {
            new_path(Path::new(&input.path))?
        };
        let target = match method {
            "database.open" => {
                let conn = connect(&target_path)?;
                verify(&conn, &target_path)?
            }
            "database.export" => {
                let (_, mut source) = selected(root)?;
                source.path = target_path.clone();
                source.completed_operations.clear();
                source
            }
            _ => Locator {
                schema_version: 1,
                database_id: Uuid::new_v4(),
                path: target_path.clone(),
                completed_operations: vec![],
            },
        };
        let result = info(&target, true, None);
        let staging = target_path
            .parent()
            .unwrap()
            .join(format!(".pts-db-{}.sqlite3", Uuid::new_v4()));
        let operation = OperationReceipt {
            method: method.into(),
            params,
            result,
            before_context: current_context,
            target,
            staging,
        };
        receipts.insert(input.request_id.to_string(), operation.clone());
        // Prepare durably BEFORE creating a file or changing the active pointer.
        let journal_bytes = serde_json::to_vec(&receipts).unwrap();
        let mut future = if method == "database.export" {
            current.clone().unwrap()
        } else {
            operation.target.clone()
        };
        future.completed_operations = current
            .as_ref()
            .map(|v| v.completed_operations.clone())
            .unwrap_or_default();
        future.completed_operations.push(input.request_id);
        if journal_bytes.len() > 4 * 1024 * 1024
            || serde_json::to_vec_pretty(&future).unwrap().len() > 4 * 1024 * 1024
        {
            return Err(ApiError::new(
                ErrorCode::RecoveryRequired,
                "История операций базы превышает 4 MiB; исходная база не изменена",
            ));
        }
        atomic(&receipts_path, &journal_bytes)?;
        operation
    };
    let target = &operation.target.path;
    if method != "database.open" {
        if fs::symlink_metadata(target).is_ok() {
            let conn = connect(target)?;
            let actual = verify(&conn, target)?;
            let owner: Option<String> = conn
                .query_row(
                    "SELECT value FROM metadata WHERE key='export_operation_id'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            if actual.database_id != operation.target.database_id
                || owner.as_deref() != Some(input.request_id.to_string().as_str())
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Целевой файл занят другой операцией",
                ));
            }
        } else {
            // A prepared random staging path belongs only to this operation.
            if fs::symlink_metadata(&operation.staging).is_ok() {
                safe_file(&operation.staging)?;
                fs::remove_file(&operation.staging).map_err(io)?;
            }
            if method == "database.create" {
                fresh(
                    &operation.staging,
                    Some(operation.target.database_id),
                    Some(input.request_id),
                )?;
            } else {
                let (source, _) = selected(root)?;
                reserve(&operation.staging)?;
                let mut destination = connect(&operation.staging)?;
                {
                    let backup =
                        rusqlite::backup::Backup::new(&source, &mut destination).map_err(sql)?;
                    backup
                        .run_to_completion(100, Duration::from_millis(10), None)
                        .map_err(sql)?;
                }
                destination.execute("INSERT INTO metadata(key,value) VALUES('export_operation_id',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[input.request_id.to_string()]).map_err(sql)?;
                verify(&destination, &operation.staging)?;
            }
            File::open(&operation.staging)
                .map_err(io)?
                .sync_all()
                .map_err(io)?;
            publish_new(&operation.staging, target)?;
            File::open(target.parent().unwrap())
                .map_err(io)?
                .sync_all()
                .map_err(io)?;
        }
    }
    let connection = connect(target)?;
    let verified = verify(&connection, target)?;
    if verified.database_id != operation.target.database_id {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "ID целевой базы изменился",
        ));
    }
    let mut activated = if method == "database.export" {
        current.clone().ok_or_else(|| {
            ApiError::new(ErrorCode::RecoveryRequired, "Нет выбранной исходной базы")
        })?
    } else {
        operation.target.clone()
    };
    // Completion and active pointer are one atomic document: a lost response
    // cannot recreate a file, switch back later, or turn success into failure.
    if let Some(raw) = damaged_pointer {
        let mut current_raw = Vec::new();
        safe_file(&pointer)?
            .take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut current_raw)
            .map_err(io)?;
        if raw != current_raw {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Повреждённый указатель изменился во время восстановления",
            ));
        }
        let backup = root.join(format!("active-database-recovery-{}.json", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(backup)
            .map_err(io)?;
        file.write_all(&raw).map_err(io)?;
        file.sync_all().map_err(io)?;
        File::open(root).map_err(io)?.sync_all().map_err(io)?;
    } else if serde_json::to_value(locator(root)?).unwrap()
        != serde_json::to_value(&current).unwrap()
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Активная база изменилась во время переключения",
        ));
    }
    let mut completed = current.map(|v| v.completed_operations).unwrap_or_default();
    completed.push(input.request_id);
    activated.completed_operations = completed;
    select(root, &activated)?;
    Ok(operation.result)
}

pub(super) fn definitely_missing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            for parent in path.ancestors().skip(1) {
                match fs::symlink_metadata(parent) {
                    Ok(meta) => {
                        return Ok(meta.is_dir()
                            && !meta.file_type().is_symlink()
                            && parent.canonicalize().map_err(io)? == parent);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(io(e)),
                }
            }
            Ok(false)
        }
        Err(e) => Err(io(e)),
    }
}
/// Read canonical PTS and legacy LTT markers without modifying the project folder.
/// If both names exist they must describe the same project.
pub(super) fn project_marker(root: &Path) -> Result<Option<Marker>> {
    let mut found: Option<Marker> = None;
    for name in [".pts-project.json", ".ltt-project.json"] {
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let marker: Marker = parse(&read_text(&path, 4096)?)?;
                if marker.schema_version != 1 {
                    return Err(ApiError::new(
                        ErrorCode::UnsupportedSchema,
                        "Неизвестная версия маркера проекта",
                    ));
                }
                if found
                    .as_ref()
                    .is_some_and(|known| known.project_id != marker.project_id)
                {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "Маркеры PTS и LTT относятся к разным проектам",
                    ));
                }
                found = Some(marker);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(io(error)),
        }
    }
    Ok(found)
}

pub(super) fn ensure_marker(root: &Path, id: Uuid) -> Result<()> {
    let path = root.join(".pts-project.json");
    if let Some(marker) = project_marker(root)? {
        if marker.project_id != id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Маркер принадлежит другому проекту",
            ));
        }
        return Ok(());
    }
    let temporary = root.join(format!(".pts-marker-{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)
        .map_err(io)?;
    file.write_all(
        &serde_json::to_vec_pretty(&Marker {
            schema_version: 1,
            project_id: id,
        })
        .unwrap(),
    )
    .map_err(io)?;
    file.sync_all().map_err(io)?;
    publish_new(&temporary, &path)?;
    File::open(root).map_err(io)?.sync_all().map_err(io)
}
fn decode_legacy_task(mut value: Value) -> Result<Task> {
    match value.get("schema_version").and_then(Value::as_u64) {
        Some(1) => {
            if value.get("parent_task_id").is_some() {
                return Err(ApiError::field("parent_task_id", "Поле отсутствует в v1"));
            }
            value["schema_version"] = json!(2);
            value["parent_task_id"] = Value::Null;
        }
        Some(2) => (),
        _ => {
            return Err(ApiError::new(
                ErrorCode::UnsupportedSchema,
                "Неподдерживаемая версия задачи",
            ));
        }
    }
    let task: Task = decode(value)?;
    task.validate()?;
    Ok(task)
}
pub(super) fn import_project(
    conn: &Connection,
    root: &Path,
    project: &Project,
    path: &str,
    connected: &str,
) -> Result<()> {
    directory(&root.join(".tasks"))?;
    project.validate()?;
    let manifest: Project = parse(&read_text(&root.join(".tasks/project.json"), 262144)?)?;
    if manifest.id != project.id {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "ID старого проекта изменился",
        ));
    }
    conn.execute(
        "INSERT INTO projects(id,json,path,connected_at) VALUES(?1,?2,?3,?4)",
        params![project.id.to_string(), encode(project)?, path, connected],
    )
    .map_err(sql)?;
    let tasks_dir = root.join(".tasks/tasks");
    directory(&tasks_dir)?;
    let entries = fs::read_dir(&tasks_dir)
        .map_err(io)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(io)?;
    if entries.len() > 20000 {
        return Err(ApiError::field("tasks", "Лимит проекта: 20000 задач"));
    }
    for entry in entries {
        let entry_path = entry.path();
        if entry_path.extension().is_none_or(|v| v != "json") {
            continue;
        }
        let raw = read_text(&entry_path, 262144)?;
        let task = decode_legacy_task(strict_json(raw.as_bytes())?)?;
        if task.project_id != project.id
            || entry_path.file_stem().and_then(|v| v.to_str()) != Some(task.id.to_string().as_str())
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Неверный ID импортируемой задачи",
            ));
        }
        let stored = if strict_json(raw.as_bytes())?["schema_version"] == 2 {
            raw
        } else {
            encode(&task)?
        };
        conn.execute(
            "INSERT INTO tasks(project_id,id,json,etag) VALUES(?1,?2,?3,?4)",
            params![
                project.id.to_string(),
                task.id.to_string(),
                stored,
                hash(stored.as_bytes())
            ],
        )
        .map_err(sql)?;
    }
    let order_path = root.join(".tasks/task-order.json");
    if fs::symlink_metadata(&order_path).is_ok() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Order {
            schema_version: u32,
            project_id: Uuid,
            task_ids: Vec<Uuid>,
        }
        let order: Order = parse(&read_text(&order_path, 1024 * 1024)?)?;
        if order.schema_version != 1
            || order.project_id != project.id
            || order.task_ids.len() > 20000
            || order.task_ids.iter().copied().collect::<HashSet<_>>().len() != order.task_ids.len()
        {
            return Err(ApiError::new(
                ErrorCode::RecoveryRequired,
                "Некорректный порядок старого проекта",
            ));
        }
        conn.execute(
            "INSERT INTO orders(project_id,ids) VALUES(?1,?2)",
            params![
                project.id.to_string(),
                serde_json::to_string(&order.task_ids).unwrap()
            ],
        )
        .map_err(sql)?;
    }
    Ok(())
}
fn migrate(root: &Path, target: &Path) -> Result<Locator> {
    let registry: Registry = parse(&read_text(&root.join("registry.json"), 4 * 1024 * 1024)?)?;
    registry.validate()?;
    let staging = root.join(format!(".pts-migration-{}.sqlite3", Uuid::new_v4()));
    reserve(&staging)?;
    let result = (|| {
        let mut conn = connect(&staging)?;
        let id = Uuid::new_v4();
        schema(&conn, id, registry.personal_project_id)?;
        let tx = conn.transaction().map_err(sql)?;
        for entry in &registry.projects {
            let folder = Path::new(&entry.canonical_path);
            if definitely_missing(folder)? {
                let mut placeholder = Project::new(entry.last_known_name.clone());
                placeholder.id = entry.project_id;
                placeholder.created_at = entry.connected_at.clone();
                placeholder.updated_at = entry.connected_at.clone();
                tx.execute(
                    "INSERT INTO projects(id,json,path,connected_at) VALUES(?1,?2,?3,?4)",
                    params![
                        entry.project_id.to_string(),
                        encode(&placeholder)?,
                        entry.canonical_path,
                        entry.connected_at
                    ],
                )
                .map_err(sql)?;
                tx.execute("INSERT INTO pending_imports(project_id,reason) VALUES(?1,?2)",params![entry.project_id.to_string(),"Старые задачи ещё не импортированы: папка недоступна. Подключите папку для восстановления."]).map_err(sql)?;
                continue;
            }
            directory(folder)?;
            directory(&folder.join(".tasks"))?;
            let project: Project = parse(&read_text(&folder.join(".tasks/project.json"), 262144)?)?;
            if project.id != entry.project_id {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "ID проекта не совпадает с реестром",
                ));
            }
            import_project(
                &tx,
                folder,
                &project,
                if project.id == registry.personal_project_id {
                    ""
                } else {
                    &entry.canonical_path
                },
                &entry.connected_at,
            )?;
            if project_marker(folder)?.is_some_and(|marker| marker.project_id != project.id) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Конфликт маркера при миграции",
                ));
            }
        }
        let journal = root.join("journal");
        if journal.exists() {
            directory(&journal)?;
            for entry in fs::read_dir(&journal).map_err(io)? {
                let path = entry.map_err(io)?.path();
                if path.extension().is_none_or(|v| v != "json") {
                    continue;
                }
                let receipt: Value = strict_json(read_text(&path, 2 * 1024 * 1024)?.as_bytes())?;
                if receipt["complete"] != true {
                    return Err(ApiError::new(
                        ErrorCode::RecoveryRequired,
                        "Старая операция не завершена. Завершите её прежней версией перед миграцией",
                    ));
                }
                let key = path.file_stem().unwrap().to_string_lossy();
                let mut result = receipt["result"].clone();
                if result.get("task").is_some() {
                    result["task"] = json!(decode_legacy_task(result["task"].take())?);
                }
                tx.execute(
                    "INSERT INTO legacy_receipts(key,payload,result) VALUES(?1,?2,?3)",
                    params![
                        key,
                        serde_json::to_string(&receipt["payload"]).unwrap(),
                        serde_json::to_string(&result).unwrap()
                    ],
                )
                .map_err(sql)?;
            }
        }
        tx.commit().map_err(sql)?;
        verify(&conn, &staging)?;
        drop(conn);
        File::open(&staging).map_err(io)?.sync_all().map_err(io)?;
        publish_new(&staging, target)?;
        File::open(root).map_err(io)?.sync_all().map_err(io)?;
        for entry in &registry.projects {
            if entry.project_id != registry.personal_project_id {
                let folder = Path::new(&entry.canonical_path);
                if directory(folder).is_ok() {
                    let _ = ensure_marker(folder, entry.project_id);
                }
            }
        }
        Ok(Locator {
            schema_version: 1,
            database_id: id,
            path: target.to_owned(),
            completed_operations: vec![],
        })
    })();
    if staging.exists() {
        let _ = fs::remove_file(&staging);
    }
    result
}

#[cfg(test)]
mod rename_compatibility_tests {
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
}

#[cfg(test)]
mod installation_lock_tests {
    use super::*;
    use std::{sync::mpsc, thread};

    #[test]
    fn public_database_reads_wait_for_first_initialization() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        thread::scope(|scope| {
            let guard = installation_lock(root).unwrap();
            let pending = root.join("tasks.sqlite3");
            reserve(&pending).unwrap();

            let (started_tx, started_rx) = mpsc::channel();
            let (result_tx, result_rx) = mpsc::channel();
            let started_info = started_tx.clone();
            let result_info = result_tx.clone();
            scope.spawn(move || {
                started_info.send(()).unwrap();
                result_info
                    .send(database_info(root).map(|info| info["database_id"].clone()))
                    .unwrap();
            });
            scope.spawn(move || {
                started_tx.send(()).unwrap();
                result_tx
                    .send(active_database_id(root).map(|id| json!(id)))
                    .unwrap();
            });
            started_rx.recv().unwrap();
            started_rx.recv().unwrap();
            let early = result_rx.recv_timeout(Duration::from_millis(100));

            fs::remove_file(pending).unwrap();
            let (_, initialized) = initialize(root).unwrap();
            drop(guard);

            assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
            for _ in 0..2 {
                let read = result_rx
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .unwrap();
                assert_eq!(read, json!(initialized.database_id));
            }

            let store = crate::Store::new(root).unwrap();
            let info = store.request("database.get", json!({})).unwrap();
            assert_eq!(info["database_id"], json!(initialized.database_id));
        });
    }
}
