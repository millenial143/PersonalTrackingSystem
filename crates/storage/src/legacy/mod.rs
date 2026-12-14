#[cfg(test)]
mod hierarchy_tests;
mod queries;
#[cfg(test)]
mod relocation_tests;
mod task_order;
#[cfg(test)]
mod task_order_tests;
#[cfg(test)]
mod user_task_tests;
use queries::compare_tasks;
// Local file store. Fresh reads; full backup/recovery remains P05.
use pts_domain::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
const MAX_FILE: usize = 262144;
const MAX_JOURNAL: usize = 2 * 1024 * 1024;

fn io(error: std::io::Error) -> ApiError {
    let code = match error.raw_os_error() {
        Some(libc::ENOENT) => ErrorCode::NotFound,
        Some(libc::ENOSPC) => ErrorCode::DiskFull,
        Some(libc::EACCES) | Some(libc::EROFS) | Some(libc::EPERM) => ErrorCode::ReadOnly,
        _ => ErrorCode::IoError,
    };
    ApiError::new(code, format!("Файловая операция не выполнена: {error}"))
}
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(io)?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            format!("Ожидается обычный каталог: {}", path.display()),
        ));
    }
    Ok(())
}
// Reconnecting a moved folder is allowed only after proving the old root is
// absent. An inaccessible root, a missing .tasks, or a replaced symlink is not
// evidence of a move. Check the nearest existing ancestor too: lstat of a child
// below a dangling symlink otherwise also reports ENOENT.
fn missing_project_root(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            for ancestor in path.ancestors().skip(1) {
                match fs::symlink_metadata(ancestor) {
                    Ok(metadata) => {
                        return Ok(
                            metadata.is_dir() && ancestor.canonicalize().map_err(io)? == ancestor
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io(error)),
                }
            }
            Ok(false)
        }
        Err(error) => Err(io(error)),
    }
}
fn validate_connection(registry: &Registry, id: Uuid, path: &str) -> Result<()> {
    if id == registry.personal_project_id
        && registry
            .projects
            .iter()
            .any(|entry| entry.project_id == id && entry.canonical_path != path)
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Расположение личного проекта меняется только вместе с хранилищем данных",
        ));
    }
    if registry
        .projects
        .iter()
        .any(|entry| entry.canonical_path == path && entry.project_id != id)
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "По выбранному пути уже подключён другой проект",
        ));
    }
    if let Some(known) = registry
        .projects
        .iter()
        .find(|entry| entry.project_id == id)
        && known.canonical_path != path
        && !missing_project_root(Path::new(&known.canonical_path))?
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Этот project ID уже подключён по другому пути; старая папка существует или её отсутствие нельзя подтвердить",
        ));
    }
    Ok(())
}
fn mkdir(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => directory(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::DirBuilder::new().mode(0o700).create(path).map_err(io)?;
            File::open(path.parent().unwrap())
                .map_err(io)?
                .sync_all()
                .map_err(io)
        }
        Err(e) => Err(io(e)),
    }
}
fn open(path: &Path, write: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .create(write)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(io)?;
    let m = file.metadata().map_err(io)?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(ApiError::new(
            ErrorCode::ReadOnly,
            "Недопустимый тип или hardlink файла",
        ));
    }
    Ok(file)
}
fn read(path: &Path) -> Result<Vec<u8>> {
    read_limit(path, MAX_JOURNAL)
}
fn read_limit(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = open(path, false)?;
    if file.metadata().map_err(io)?.len() > limit as u64 {
        return Err(ApiError::field(
            "file",
            &format!("Файл превышает {limit} байт"),
        ));
    }
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > limit {
        return Err(ApiError::field(
            "file",
            &format!("Файл превышает {limit} байт"),
        ));
    }
    Ok(bytes)
}
fn required(value: &Value, fields: &[&str]) -> Result<()> {
    if value.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return Err(ApiError::new(
            ErrorCode::UnsupportedSchema,
            "Неподдерживаемая версия файла",
        ));
    }
    required_fields(value, fields)
}
fn required_fields(value: &Value, fields: &[&str]) -> Result<()> {
    for field in fields {
        if value.get(field).is_none() {
            return Err(ApiError::field(
                field,
                "Обязательное поле отсутствует в файле",
            ));
        }
    }
    Ok(())
}
/// Upgrade legacy task data only in memory. The caller retains the original byte etag.
fn decode_task(mut value: Value) -> Result<Task> {
    match value.get("schema_version").and_then(Value::as_u64) {
        Some(1) => {
            if value.get("parent_task_id").is_some() {
                return Err(ApiError::field(
                    "parent_task_id",
                    "Поле отсутствует в версии задачи 1",
                ));
            }
            value["schema_version"] = json!(2);
            value["parent_task_id"] = Value::Null;
        }
        Some(2) => {}
        _ => {
            return Err(ApiError::new(
                ErrorCode::UnsupportedSchema,
                "Неподдерживаемая версия задачи",
            ));
        }
    }
    required_fields(
        &value,
        &[
            "schema_version",
            "id",
            "project_id",
            "parent_task_id",
            "title",
            "description",
            "status",
            "priority",
            "planned_on",
            "due",
            "tags",
            "checklist",
            "file_links",
            "source",
            "created_at",
            "updated_at",
            "completed_at",
            "deleted_at",
            "revision",
            "extensions",
        ],
    )?;
    let task: Task = decode(value)?;
    task.validate()?;
    Ok(task)
}
/// Preserve the exact legacy file before the first actual v2 write.
fn backup_task_migration(target: &Path, before: Option<&str>, after: &str) -> Result<()> {
    if before.is_none() || strict_json(after.as_bytes())?["schema_version"] != 2 {
        return Ok(());
    }
    let raw = read_limit(target, MAX_FILE)?;
    if Some(hash(&raw).as_str()) != before {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Задача изменилась перед резервным копированием",
        ));
    }
    if strict_json(&raw)?["schema_version"] != 1 {
        return Ok(());
    }
    let task_dir = target.parent().unwrap().parent().unwrap();
    let runtime = task_dir.join(".runtime");
    mkdir(&runtime)?;
    let backups = runtime.join("migration-backups");
    mkdir(&backups)?;
    let task_backups = backups.join(target.file_stem().unwrap());
    mkdir(&task_backups)?;
    let backup = task_backups.join(format!("{}.json", hash(&raw)));
    if current_hash(&backup)?.as_deref() == before {
        return Ok(());
    }
    // Never replace an existing backup, including a symlink or foreign content.
    atomic(&backup, &raw, None)
}
fn current_result(mut result: Value) -> Result<Value> {
    // Legacy receipts remain immutable; only their TaskView output gains the new contract.
    if let Some(task) = result.get_mut("task") {
        *task = json!(decode_task(task.take())?);
    }
    Ok(result)
}
fn load<T: DeserializeOwned>(path: &Path) -> Result<(T, String)> {
    let bytes = read(path)?;
    let value = strict_json(&bytes)?;
    if let Some(v) = value.get("schema_version").and_then(Value::as_u64)
        && v != 1
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedSchema,
            "Неподдерживаемая версия файла",
        ));
    }
    Ok((decode(value)?, hash(&bytes)))
}
fn bytes<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut b =
        serde_json::to_vec_pretty(value).map_err(|e| ApiError::field("json", &e.to_string()))?;
    b.push(b'\n');
    if b.len() > MAX_FILE {
        return Err(ApiError::field("file", "Файл превышает 256 KiB"));
    }
    Ok(b)
}
fn current_hash(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(hash(&read(path)?))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(e)),
    }
}
fn atomic(path: &Path, data: &[u8], expected: Option<&str>) -> Result<()> {
    let parent = path.parent().unwrap();
    directory(parent)?;
    if current_hash(path)?.as_deref() != expected {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "Файл изменён другим редактором",
        ));
    }
    let temp = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temp)
        .map_err(io)?;
    let result = (|| {
        f.write_all(data).map_err(io)?;
        f.sync_all().map_err(io)?;
        if current_hash(path)?.as_deref() != expected {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Файл изменён перед сохранением",
            ));
        }
        fs::rename(&temp, path).map_err(io)?;
        File::open(parent).map_err(io)?.sync_all().map_err(io)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
fn save_receipt(path: &Path, r: &Receipt, expected: Option<&str>) -> Result<()> {
    let mut b =
        serde_json::to_vec_pretty(r).map_err(|e| ApiError::field("journal", &e.to_string()))?;
    b.push(b'\n');
    if b.len() > MAX_JOURNAL {
        return Err(ApiError::field("journal", "Превышен лимит квитанции 2 MiB"));
    }
    atomic(path, &b, expected)
}
fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let mut targets = vec![
        dir.to_path_buf(),
        dir.join("tasks"),
        dir.join("project.json"),
    ];
    if dir.join(".runtime").exists() {
        targets.push(dir.join(".runtime"));
    }
    targets.iter().all(|p| {
        let Ok(path) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
            return false;
        }; // SAFETY: CString provides a valid path.
        unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
    })
}
fn save<T: Serialize>(path: &Path, value: &T, expected: Option<&str>) -> Result<()> {
    atomic(path, &bytes(value)?, expected)
}
fn lock(path: &Path) -> Result<File> {
    let file = open(path, true)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(25))
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(ApiError::new(
                    ErrorCode::Busy,
                    "Проект занят другим процессом",
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
        }
    }
}
fn project_dir(root: &Path) -> Result<PathBuf> {
    directory(root)?;
    let tasks = root.join(".tasks");
    directory(&tasks)?;
    directory(&tasks.join("tasks"))?;
    if fs::symlink_metadata(tasks.join(".runtime")).is_ok() {
        directory(&tasks.join(".runtime"))?;
    }
    Ok(tasks)
}
fn project_lock(tasks: &Path) -> Result<File> {
    mkdir(&tasks.join(".runtime"))?;
    lock(&tasks.join(".runtime/write.lock"))
}
fn read_project(root: &Path) -> Result<(Project, String)> {
    let tasks = project_dir(root)?;
    let raw = read_limit(&tasks.join("project.json"), MAX_FILE)?;
    let value = strict_json(&raw)?;
    required(
        &value,
        &[
            "schema_version",
            "id",
            "name",
            "description",
            "created_at",
            "updated_at",
            "archived_at",
            "revision",
        ],
    )?;
    let p: Project = decode(value)?;
    let e = hash(&raw);
    p.validate()?;
    Ok((p, e))
}

// Some filesystems (including ntfs-3g/FUSE) cannot rename directories with
// RENAME_NOREPLACE. Reserve the destination with exclusive mkdir instead of
// using a racy exists-check followed by ordinary rename.
struct ProjectReservation {
    root: PathBuf,
    owned: Vec<(PathBuf, fs::Metadata)>,
    committed: bool,
}
impl ProjectReservation {
    fn new(root: &Path) -> Result<Self> {
        fs::DirBuilder::new().mode(0o700).create(root).map_err(io)?;
        let metadata = fs::symlink_metadata(root).map_err(io)?;
        Ok(Self {
            root: root.to_owned(),
            owned: vec![(root.to_owned(), metadata)],
            committed: false,
        })
    }
    fn mkdir(&mut self, name: &str) -> Result<()> {
        let path = self.root.join(name);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(io)?;
        self.owned
            .push((path.clone(), fs::symlink_metadata(&path).map_err(io)?));
        Ok(())
    }
    fn publish(&mut self, source: &Path, name: &str) -> Result<()> {
        let path = self.root.join(name);
        let metadata = fs::symlink_metadata(source).map_err(io)?;
        // link fails when the destination exists, including a symlink. Both
        // locations are inside the project, so this stays on one filesystem.
        fs::hard_link(source, &path).map_err(io)?;
        self.owned.push((path, metadata));
        // The store rejects hardlinked files. Removing the staging link makes
        // the published file readable; concurrent readers fail safely until then.
        fs::remove_file(source).map_err(io)
    }
}
fn same_file(path: &Path, expected: &fs::Metadata) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|actual| actual.dev() == expected.dev() && actual.ino() == expected.ino())
}
impl Drop for ProjectReservation {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        for (path, metadata) in self.owned.iter().rev() {
            if !same_file(&self.root, &self.owned[0].1) {
                break;
            }
            if same_file(path, metadata) {
                // Never recursively remove a reservation: another writer may
                // have added files. Leave unknown entries for manual recovery.
                if metadata.is_dir() {
                    let _ = fs::remove_dir(path);
                } else {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
}
fn publish_project_fallback(staging: &Path, target: &Path) -> Result<()> {
    let mut reservation = ProjectReservation::new(target)?;
    reservation.mkdir("tasks")?;
    reservation.mkdir(".runtime")?;
    reservation.publish(&staging.join(".gitignore"), ".gitignore")?;
    // Publish a valid manifest only after the other required entries exist.
    reservation.publish(&staging.join("project.json"), "project.json")?;
    // Persist removal of the staging links too: resurrecting either link after
    // a crash would violate the store's single-link file invariant.
    File::open(staging).map_err(io)?.sync_all().map_err(io)?;
    File::open(target).map_err(io)?.sync_all().map_err(io)?;
    File::open(target.parent().unwrap())
        .map_err(io)?
        .sync_all()
        .map_err(io)?;
    reservation.committed = true;
    Ok(())
}

fn make_project(root: &Path, name: String) -> Result<Project> {
    let target = root.join(".tasks");
    if fs::symlink_metadata(&target).is_ok() {
        return read_project(root).map(|p| p.0);
    }
    let project = Project::new(name);
    project.validate()?;
    let staging = root.join(format!(".pts-init-{}", Uuid::new_v4()));
    mkdir(&staging)?;
    let result = (|| {
        mkdir(&staging.join("tasks"))?;
        mkdir(&staging.join(".runtime"))?;
        save(&staging.join("project.json"), &project, None)?;
        atomic(&staging.join(".gitignore"), b".runtime/\n*.tmp\n", None)?;
        // Never replace an existing .tasks, including an empty foreign directory.
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(staging.as_os_str().as_bytes()).unwrap();
        let to = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid NUL-terminated paths; NOREPLACE prohibits replacing foreign data.
        if unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } != 0
        {
            let error = std::io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) => {
                    publish_project_fallback(&staging, &target)?;
                }
                _ => return Err(io(error)),
            }
        }
        File::open(root).map_err(io)?.sync_all().map_err(io)?;
        Ok(project)
    })();
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema_version: u32,
    method: String,
    payload: Value,
    target: Target,
    before: Option<String>,
    after: String,
    result: Value,
    complete: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Target {
    Registry,
    Task { project_id: Uuid, task_id: Uuid },
    TaskOrder { project_id: Uuid },
}
pub struct Store {
    root: PathBuf,
    caller: String,
}
impl Store {
    pub fn new(root: &Path) -> Result<Self> {
        directory(root)?;
        Ok(Self {
            root: root.canonicalize().map_err(io)?,
            caller: "owner".into(),
        })
    }
    pub fn for_caller(mut self, caller: &str) -> Self {
        self.caller = caller.into();
        self
    }
    fn registry(&self) -> Result<(Registry, String)> {
        let (r, e): (Registry, String) = load(&self.root.join("registry.json"))?;
        r.validate()?;
        Ok((r, e))
    }
    fn init(&self) -> Result<()> {
        let manifest = self.root.join("storage.json");
        if !manifest.try_exists().map_err(io)? {
            save(
                &manifest,
                &StorageManifest {
                    schema_version: 1,
                    storage_id: Uuid::new_v4(),
                    created_at: now(),
                },
                None,
            )?;
        } else {
            let (m, _): (StorageManifest, String) = load(&manifest)?;
            schema(m.schema_version)?;
            timestamp(&m.created_at)?;
        }
        let registry = self.root.join("registry.json");
        if registry.try_exists().map_err(io)? {
            self.registry()?;
            return Ok(());
        }
        let personal = self.root.join("personal");
        mkdir(&personal)?;
        let p = make_project(&personal, "Личное".into())?;
        save(
            &registry,
            &Registry {
                schema_version: 1,
                revision: 1,
                personal_project_id: p.id,
                projects: vec![RegistryEntry {
                    project_id: p.id,
                    canonical_path: personal
                        .to_str()
                        .ok_or_else(|| ApiError::field("path", "Путь должен быть UTF-8"))?
                        .into(),
                    connected_at: now(),
                    last_known_name: p.name,
                }],
            },
            None,
        )
    }
    fn entry(&self, id: Uuid) -> Result<RegistryEntry> {
        self.registry()?
            .0
            .projects
            .into_iter()
            .find(|p| p.project_id == id)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "Проект не подключён"))
    }
    fn checked_project(&self, id: Uuid) -> Result<(RegistryEntry, Project, PathBuf)> {
        let e = self.entry(id)?;
        let root = PathBuf::from(&e.canonical_path);
        if !root.exists() {
            return Err(ApiError::new(
                ErrorCode::ProjectUnavailable,
                "Папка проекта недоступна",
            ));
        }
        if root.canonicalize().map_err(io)? != root {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "Расположение проекта изменено",
            ));
        }
        let (p, _) = read_project(&root)?;
        if p.id != id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "В папке находится другой проект",
            ));
        }
        Ok((e, p, project_dir(&root)?))
    }
    fn project_view(&self, e: &RegistryEntry) -> ProjectView {
        let result = self.checked_project(e.project_id).and_then(|(_, p, dir)| {
            let etag = hash(&read(&dir.join("project.json"))?);
            let availability = if writable(&dir) {
                Availability::Available
            } else {
                Availability::ReadOnly
            };
            Ok((p, etag, availability))
        });
        match result {
            Ok((p, etag, availability)) => ProjectView {
                parent_project_id: None,
                project: Some(p.clone()),
                project_id: p.id,
                canonical_path: e.canonical_path.clone(),
                name: p.name,
                availability,
                etag: Some(etag),
                diagnostics: vec![],
            },
            Err(error) => ProjectView {
                parent_project_id: None,
                project: None,
                project_id: e.project_id,
                canonical_path: e.canonical_path.clone(),
                name: e.last_known_name.clone(),
                availability: if matches!(error.code, ErrorCode::UnsupportedSchema) {
                    Availability::SchemaUnsupported
                } else {
                    Availability::Unavailable
                },
                etag: None,
                diagnostics: vec![Diagnostic {
                    path: e.canonical_path.clone(),
                    code: error.code,
                    message: error.message,
                }],
            },
        }
    }
    fn task(&self, project: Uuid, id: Uuid) -> Result<TaskView> {
        let (_, _, dir) = self.checked_project(project)?;
        self.task_at(&dir, id, project)
    }
    fn task_at(&self, dir: &Path, id: Uuid, project: Uuid) -> Result<TaskView> {
        let path = dir.join("tasks").join(format!("{id}.json"));
        let raw = read_limit(&path, MAX_FILE)?;
        let task = decode_task(strict_json(&raw)?)?;
        let etag = hash(&raw);
        task.validate()?;
        if task.id != id || task.project_id != project {
            return Err(ApiError::field(
                "id",
                "ID задачи, имя файла или проект не совпадают",
            ));
        }
        Ok(TaskView {
            task,
            etag,
            availability: Availability::Available,
            committed: false,
            index_pending: false,
        })
    }
    fn target(&self, target: &Target) -> Result<PathBuf> {
        match target {
            Target::Registry => Ok(self.root.join("registry.json")),
            Target::Task {
                project_id,
                task_id,
            } => Ok(self
                .checked_project(*project_id)?
                .2
                .join("tasks")
                .join(format!("{task_id}.json"))),
            Target::TaskOrder { project_id } => {
                Ok(self.checked_project(*project_id)?.2.join("task-order.json"))
            }
        }
    }
    fn transact(
        &self,
        method: &str,
        payload: Value,
        request_id: Uuid,
        prepare: impl FnOnce() -> Result<(Target, Option<String>, Vec<u8>, Value)>,
    ) -> Result<Value> {
        let journal = self.root.join("journal");
        mkdir(&journal)?;
        let receipt_path = journal.join(format!(
            "{}.json",
            hash(format!("{}:{method}:{request_id}", self.caller).as_bytes())
        ));
        let (mut receipt, prior) = if receipt_path.try_exists().map_err(io)? {
            let (r, e): (Receipt, String) = load(&receipt_path)?;
            schema(r.schema_version)?;
            if r.method != method || r.payload != payload {
                return Err(ApiError::new(
                    ErrorCode::IdempotencyMismatch,
                    "request_id уже использован с другими данными",
                ));
            }
            if r.complete {
                return current_result(r.result);
            }
            (r, Some(e))
        } else {
            let (target, before, after, result) = prepare()?;
            let r = Receipt {
                schema_version: 1,
                method: method.into(),
                payload,
                target,
                before,
                after: String::from_utf8(after).unwrap(),
                result,
                complete: false,
            };
            save_receipt(&receipt_path, &r, None)?;
            let e = hash(&read(&receipt_path)?);
            (r, Some(e))
        };
        // The minimal durable intent supports retry of exactly this single-file write.
        // Unknown external bytes are never overwritten; full recovery UI is P05.
        let target = self.target(&receipt.target)?;
        match &receipt.target {
            Target::Task {
                project_id,
                task_id,
            } => {
                let task = decode_task(strict_json(receipt.after.as_bytes())?)?;
                task.validate()?;
                if task.id != *task_id || task.project_id != *project_id {
                    return Err(ApiError::new(
                        ErrorCode::RecoveryRequired,
                        "Некорректная квитанция операции",
                    ));
                }
            }
            Target::Registry => {
                let registry: Registry = decode(strict_json(receipt.after.as_bytes())?)?;
                registry.validate()?;
            }
            Target::TaskOrder { project_id } => {
                task_order::validate_order(receipt.after.as_bytes(), *project_id)?;
            }
        }
        let actual = current_hash(&target)?;
        let after_hash = hash(receipt.after.as_bytes());
        if actual.as_deref() != Some(&after_hash) {
            if actual != receipt.before {
                return Err(ApiError::new(
                    ErrorCode::RecoveryRequired,
                    "Незавершённая операция конфликтует с внешней правкой",
                ));
            }
            if matches!(receipt.target, Target::TaskOrder { .. }) {
                // Retry a prepared intent only while the project snapshot is still
                // the one the user moved. Already committed receipts replay above.
                self.validate_reorder_snapshot(decode(receipt.payload.clone())?)?;
            }
            if matches!(receipt.target, Target::Registry) && method == "projects.connect" {
                // A pending receipt must not reconnect a different manifest or
                // a duplicate whose old folder reappeared since preparation.
                let result: ProjectView = decode(receipt.result.clone())?;
                let path = Path::new(&result.canonical_path);
                if path.canonicalize().map_err(io)? != path
                    || read_project(path)?.0.id != result.project_id
                {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "Выбранная папка или project ID изменились во время подключения",
                    ));
                }
                validate_connection(
                    &self.registry()?.0,
                    result.project_id,
                    &result.canonical_path,
                )?;
            }
            if matches!(receipt.target, Target::Task { .. }) {
                // A failed intent can be retried after another relation changed. Recheck
                // at commit time too; an already committed replay remains idempotent.
                if method == "tasks.create"
                    || (method == "tasks.update"
                        && receipt
                            .payload
                            .get("patch")
                            .and_then(|p| p.get("parent_task_id"))
                            .is_some())
                {
                    let task = decode_task(strict_json(receipt.after.as_bytes())?)?;
                    self.validate_parent(target.parent().unwrap().parent().unwrap(), &task)?;
                }
                backup_task_migration(&target, receipt.before.as_deref(), &receipt.after)?;
            }
            atomic(&target, receipt.after.as_bytes(), receipt.before.as_deref())?;
        }
        receipt.complete = true;
        if save_receipt(&receipt_path, &receipt, prior.as_deref()).is_err() {
            eprintln!("tracker receipt completion pending; files committed");
        }
        current_result(receipt.result)
    }
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        let request_id = params
            .get("request_id")
            .and_then(Value::as_str)
            .map(String::from);
        let result = (|| {
            let _guard = lock(&self.root.join("tracker.lock"))?;
            self.init()?;
            match method {
                "projects.list" => {
                    let _: Empty = decode(params)?;
                    let registry = self.registry()?.0;
                    Ok(json!(ProjectsList {
                        projects: registry
                            .projects
                            .iter()
                            .map(|e| self.project_view(e))
                            .collect(),
                        personal_project_id: Some(registry.personal_project_id)
                    }))
                }
                "projects.get" => {
                    let p: ProjectId = decode(params)?;
                    Ok(json!(self.project_view(&self.entry(p.project_id)?)))
                }
                "projects.connect" => self.connect(decode(params)?),
                "tasks.get" => {
                    let p: GetTask = decode(params)?;
                    Ok(json!(self.task(p.project_id, p.task_id)?))
                }
                "tasks.list" => self.list(decode(params)?),
                "tasks.create" => self.create(decode(params)?),
                "tasks.update" => self.update(decode(params)?),
                "tasks.delete" => self.mutate(decode(params)?, true),
                "tasks.restore" => self.mutate(decode(params)?, false),
                "tasks.copy" => self.copy_task(decode(params)?),
                "tasks.reorder" => self.reorder_task(decode(params)?),
                "dashboard.get" => self.dashboard(decode(params)?),
                _ => Err(ApiError::new(
                    ErrorCode::ValidationError,
                    "Метод не реализован на этапе P02",
                )),
            }
        })();
        result.map_err(|mut e| {
            e.request_id = request_id;
            e
        })
    }
    fn preflight(&self, method: &str, request_id: Uuid, payload: &Value) -> Result<()> {
        let p = self.root.join("journal").join(format!(
            "{}.json",
            hash(format!("{}:{method}:{request_id}", self.caller).as_bytes())
        ));
        if p.try_exists().map_err(io)? {
            let (r, _): (Receipt, String) = load(&p)?;
            if r.method != method || r.payload != *payload {
                return Err(ApiError::new(
                    ErrorCode::IdempotencyMismatch,
                    "request_id уже использован с другими данными",
                ));
            }
        }
        Ok(())
    }
    fn connect(&self, mut input: ConnectProject) -> Result<Value> {
        let path = Path::new(&input.path).canonicalize().map_err(|_| {
            ApiError::new(ErrorCode::ProjectUnavailable, "Выбранная папка недоступна")
        })?;
        directory(&path)?;
        input.path = path
            .to_str()
            .ok_or_else(|| ApiError::field("path", "Путь должен быть UTF-8"))?
            .into();
        input.name = input.name.map(|s| s.trim().to_owned());
        self.preflight("projects.connect", input.request_id, &json!(input))?;
        let (registry, _) = self.registry()?;
        let name = input.name.clone().unwrap_or_else(|| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        Project::new(name.clone()).validate()?;
        if registry
            .projects
            .iter()
            .any(|e| e.canonical_path == input.path)
            && fs::symlink_metadata(path.join(".tasks")).is_err()
        {
            return Err(ApiError::new(
                ErrorCode::ProjectUnavailable,
                "У подключённого проекта исчезла .tasks; автоматическое создание запрещено",
            ));
        }
        // Existing unknown .tasks is rejected before any writes inside it.
        let project = if fs::symlink_metadata(path.join(".tasks")).is_ok() {
            read_project(&path)?.0
        } else {
            make_project(&path, name)?
        };
        validate_connection(&registry, project.id, &input.path)?;
        let dir = project_dir(&path)?;
        let availability = if writable(&dir) {
            Availability::Available
        } else {
            Availability::ReadOnly
        };
        let _guard = if matches!(availability, Availability::Available) {
            Some(project_lock(&dir)?)
        } else {
            None
        };
        let payload = serde_json::to_value(&input).unwrap();
        self.transact("projects.connect", payload, input.request_id, || {
            let (mut registry, etag) = self.registry()?;
            if let Some(known) = registry
                .projects
                .iter_mut()
                .find(|e| e.project_id == project.id)
            {
                if known.canonical_path != input.path {
                    known.canonical_path = input.path.clone();
                    known.last_known_name = project.name.clone();
                    registry.revision += 1;
                }
            } else {
                registry.projects.push(RegistryEntry {
                    project_id: project.id,
                    canonical_path: input.path.clone(),
                    connected_at: now(),
                    last_known_name: project.name.clone(),
                });
                registry.revision += 1;
            }
            let result = ProjectView {
                parent_project_id: None,
                project: Some(project.clone()),
                project_id: project.id,
                canonical_path: input.path,
                name: project.name,
                availability,
                etag: Some(hash(&read(&dir.join("project.json"))?)),
                diagnostics: vec![],
            };
            Ok((
                Target::Registry,
                Some(etag),
                bytes(&registry)?,
                json!(result),
            ))
        })
    }
    fn validate_parent(&self, dir: &Path, task: &Task) -> Result<()> {
        let mut next = task.parent_task_id;
        let mut seen = std::collections::HashSet::from([task.id]);
        while let Some(id) = next {
            if !seen.insert(id) {
                return Err(ApiError::field(
                    "parent_task_id",
                    "Вложенность задач не может содержать цикл",
                ));
            }
            if seen.len() > 20000 {
                return Err(ApiError::field(
                    "parent_task_id",
                    "Превышен лимит глубины задач проекта",
                ));
            }
            let parent = self.task_at(dir, id, task.project_id).map_err(|error| {
                if matches!(error.code, ErrorCode::NotFound) {
                    ApiError::field(
                        "parent_task_id",
                        "Родительская задача не найдена в этом проекте",
                    )
                } else {
                    error
                }
            })?;
            if parent.task.deleted_at.is_some() {
                return Err(ApiError::field(
                    "parent_task_id",
                    "Родительская задача находится в корзине",
                ));
            }
            next = parent.task.parent_task_id;
        }
        Ok(())
    }
    fn create(&self, mut input: CreateTask) -> Result<Value> {
        input.title = input.title.trim().into();
        input.tags = input.tags.into_iter().map(|s| s.trim().into()).collect();
        let (_, project, dir) = self.checked_project(input.project_id)?;
        if project.archived_at.is_some() {
            return Err(ApiError::new(ErrorCode::ReadOnly, "Проект архивирован"));
        }
        if !writable(&dir) {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "Проект доступен только для чтения",
            ));
        }
        let _guard = project_lock(&dir)?;
        let request_id = input.request_id;
        let payload = json!(input);
        self.transact("tasks.create", payload, request_id, || {
            let task = Task::from_create(input, Uuid::new_v4())?;
            self.validate_parent(&dir, &task)?;
            for link in &task.file_links {
                let root = PathBuf::from(self.entry(task.project_id)?.canonical_path);
                let resolved = root.join(&link.path).canonicalize().map_err(io)?;
                if !resolved.starts_with(&root) {
                    return Err(ApiError::field(
                        "file_links",
                        "Ссылка выходит за папку проекта",
                    ));
                }
            }
            let data = bytes(&task)?;
            let result = TaskView {
                etag: hash(&data),
                task: task.clone(),
                availability: Availability::Available,
                committed: true,
                index_pending: false,
            };
            Ok((
                Target::Task {
                    project_id: task.project_id,
                    task_id: task.id,
                },
                None,
                data,
                json!(result),
            ))
        })
    }
    fn update(&self, input: UpdateTask) -> Result<Value> {
        let (_, project, dir) = self.checked_project(input.project_id)?;
        if project.archived_at.is_some() {
            return Err(ApiError::new(ErrorCode::ReadOnly, "Проект архивирован"));
        }
        if !writable(&dir) {
            return Err(ApiError::new(
                ErrorCode::ReadOnly,
                "Проект доступен только для чтения",
            ));
        }
        let _guard = project_lock(&dir)?;
        let payload = json!(input);
        self.transact("tasks.update", payload, input.request_id, || {
            let current = self.task_at(&dir, input.task_id, input.project_id)?;
            if current.etag != input.expected_etag {
                let mut e = ApiError::new(
                    ErrorCode::Conflict,
                    "Задача изменена. Прочитайте актуальную версию",
                );
                e.current = Some(json!(current));
                return Err(e);
            }
            let mut task = current.task;
            if task.deleted_at.is_some() {
                return Err(ApiError::new(ErrorCode::ReadOnly, "Задача в корзине"));
            }
            let parent_changed = input.patch.parent_task_id.is_some();
            let links_changed = input.patch.file_links.is_some();
            task.apply(input.patch)?;
            if parent_changed {
                self.validate_parent(&dir, &task)?;
            }
            if links_changed {
                self.validate_links(&task)?;
            }
            let data = bytes(&task)?;
            let result = TaskView {
                task,
                etag: hash(&data),
                availability: Availability::Available,
                committed: true,
                index_pending: false,
            };
            Ok((
                Target::Task {
                    project_id: input.project_id,
                    task_id: input.task_id,
                },
                Some(current.etag),
                data,
                json!(result),
            ))
        })
    }
    fn list_page(&self, input: ListTasks) -> Result<Value> {
        let project_id = input
            .project_id
            .ok_or_else(|| ApiError::field("project_id", "Укажите проект"))?;
        let (_, _, dir) = self.checked_project(project_id)?;
        let limit = input.limit.unwrap_or(100);
        if !(1..=500).contains(&limit) {
            return Err(ApiError::field("limit", "Допустимый limit: 1..500"));
        }
        let mut tasks = vec![];
        let mut diagnostics = vec![];
        let mut generation = Vec::new();
        let mut paths = fs::read_dir(dir.join("tasks"))
            .map_err(io)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(io)?;
        paths.sort_by_key(|e| e.file_name());
        if paths.len() > 20000 {
            return Err(ApiError::field(
                "tasks",
                "Превышен лимит 20000 файлов проекта",
            ));
        }
        for entry in paths {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let result = (|| {
                let id = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .ok_or_else(|| {
                        ApiError::field("filename", "Имя файла должно быть UUID.json")
                    })?;
                if path.file_name().unwrap().to_str() != Some(&format!("{id}.json")) {
                    return Err(ApiError::field("filename", "Неканоническое имя UUID файла"));
                }
                self.task_at(&dir, id, project_id)
            })();
            match result {
                Ok(task) => {
                    generation.extend_from_slice(task.etag.as_bytes());
                    if (input.include_deleted || task.task.deleted_at.is_none())
                        && (input.include_done
                            || !matches!(task.task.status, TaskStatus::Done | TaskStatus::Canceled))
                    {
                        tasks.push(task);
                    }
                }
                Err(e) => diagnostics.push(Diagnostic {
                    path: path.to_string_lossy().into_owned(),
                    code: e.code,
                    message: e.message,
                }),
            }
        }
        tasks.sort_by(compare_tasks);
        if diagnostics.len() > 200 {
            let count = diagnostics.len() - 200;
            diagnostics.truncate(200);
            diagnostics.push(Diagnostic {
                path: dir.join("tasks").to_string_lossy().into_owned(),
                code: ErrorCode::ValidationError,
                message: format!(
                    "Ещё {count} файлов с ошибками. Исправьте показанные файлы и обновите список."
                ),
            });
        }
        generation.extend_from_slice(
            format!(
                "{project_id}:{}:{}:{limit}",
                input.include_done, input.include_deleted
            )
            .as_bytes(),
        );
        let generation = hash(&generation);
        let offset = if let Some(cursor) = input.cursor {
            let (g, o) = cursor.split_once(':').ok_or_else(|| {
                ApiError::new(ErrorCode::CursorExpired, "Недействительный cursor")
            })?;
            if g != generation {
                return Err(ApiError::new(
                    ErrorCode::CursorExpired,
                    "Список изменился, начните чтение сначала",
                ));
            }
            o.parse::<usize>()
                .map_err(|_| ApiError::new(ErrorCode::CursorExpired, "Недействительный cursor"))?
        } else {
            0
        };
        if offset > tasks.len() {
            return Err(ApiError::new(
                ErrorCode::CursorExpired,
                "Недействительный cursor",
            ));
        }
        // Bound response bytes too: 500 individually valid large tasks cannot fit 1MiB IPC.
        let mut page = vec![];
        let mut size = 0;
        for task in tasks.iter().skip(offset).take(limit) {
            let n = serde_json::to_vec(task).unwrap().len();
            if !page.is_empty() && size + n > 700000 {
                break;
            }
            size += n;
            page.push(task.clone());
        }
        let end = offset + page.len();
        Ok(json!(TasksList {
            tasks: page,
            diagnostics,
            order_etag: None,
            next_cursor: if end < tasks.len() {
                Some(format!("{generation}:{end}"))
            } else {
                None
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    fn setup() -> (tempfile::TempDir, Store, String) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path()).unwrap();
        let projects = store.request("projects.list", json!({})).unwrap();
        let id = projects["personal_project_id"].as_str().unwrap().into();
        (root, store, id)
    }
    fn create(store: &Store, id: &str, title: &str) -> Value {
        store
            .request(
                "tasks.create",
                json!({"request_id":Uuid::new_v4(),"project_id":id,"title":title}),
            )
            .unwrap()
    }
    fn code(e: ApiError) -> Value {
        json!(e.code)
    }
    #[test]
    fn legacy_title_updates_preserve_spaces() {
        let (_root, store, id) = setup();
        let task = create(&store, &id, "Original");
        let changed = store.request("tasks.update", json!({"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":Uuid::new_v4(),"patch":{"title":"  Editing title  "}})).unwrap();
        assert_eq!(changed["task"]["title"], "  Editing title  ");
        assert_eq!(
            store
                .request(
                    "tasks.get",
                    json!({"project_id":id,"task_id":task["task"]["id"]})
                )
                .unwrap()["task"]["title"],
            "  Editing title  "
        );
    }
    #[test]
    fn fallback_publishes_readable_single_link_project() {
        let source = tempfile::tempdir().unwrap();
        let project = make_project(source.path(), "Fallback".into()).unwrap();
        let destination = tempfile::tempdir().unwrap();
        publish_project_fallback(
            &source.path().join(".tasks"),
            &destination.path().join(".tasks"),
        )
        .unwrap();
        let (actual, _) = read_project(destination.path()).unwrap();
        assert_eq!(actual.id, project.id);
        assert_eq!(
            fs::metadata(destination.path().join(".tasks/project.json"))
                .unwrap()
                .nlink(),
            1
        );
        assert!(!source.path().join(".tasks/project.json").exists());
    }
    #[test]
    fn fallback_never_replaces_existing_empty_directory_or_symlink() {
        let source = tempfile::tempdir().unwrap();
        make_project(source.path(), "Source".into()).unwrap();
        let destination = tempfile::tempdir().unwrap();
        let target = destination.path().join(".tasks");
        fs::create_dir(&target).unwrap();
        let metadata = fs::symlink_metadata(&target).unwrap();
        assert!(publish_project_fallback(&source.path().join(".tasks"), &target).is_err());
        assert!(same_file(&target, &metadata));
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        fs::remove_dir(&target).unwrap();
        let foreign = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(foreign.path(), &target).unwrap();
        assert!(publish_project_fallback(&source.path().join(".tasks"), &target).is_err());
        assert!(fs::symlink_metadata(&target).unwrap().is_symlink());
        assert_eq!(fs::read_dir(foreign.path()).unwrap().count(), 0);
        assert!(read_project(source.path()).is_ok());
    }
    #[test]
    fn fallback_concurrent_initializers_publish_exactly_one_project() {
        let destination = tempfile::tempdir().unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let jobs: Vec<_> = (0..2)
            .map(|i| {
                let target = destination.path().join(".tasks");
                let barrier = barrier.clone();
                thread::spawn(move || {
                    let source = tempfile::tempdir().unwrap();
                    let project = make_project(source.path(), format!("Source {i}")).unwrap();
                    barrier.wait();
                    publish_project_fallback(&source.path().join(".tasks"), &target)
                        .map(|_| project.id)
                })
            })
            .collect();
        let winners: Vec<_> = jobs
            .into_iter()
            .filter_map(|job| job.join().unwrap().ok())
            .collect();
        assert_eq!(winners.len(), 1);
        assert_eq!(read_project(destination.path()).unwrap().0.id, winners[0]);
    }
    #[test]
    fn fallback_cleanup_keeps_foreign_files_and_replaced_reservation() {
        let source = tempfile::tempdir().unwrap();
        fs::write(source.path().join("manifest"), b"ours").unwrap();
        let destination = tempfile::tempdir().unwrap();
        let target = destination.path().join(".tasks");
        {
            let mut reservation = ProjectReservation::new(&target).unwrap();
            reservation.mkdir("tasks").unwrap();
            fs::write(target.join("tasks/foreign"), b"keep nested").unwrap();
            fs::write(target.join("project.json"), b"keep manifest").unwrap();
            assert!(
                reservation
                    .publish(&source.path().join("manifest"), "project.json")
                    .is_err()
            );
        }
        assert_eq!(
            fs::read(target.join("project.json")).unwrap(),
            b"keep manifest"
        );
        assert_eq!(
            fs::read(target.join("tasks/foreign")).unwrap(),
            b"keep nested"
        );
        let other = destination.path().join("other");
        {
            let mut reservation = ProjectReservation::new(&other).unwrap();
            reservation.mkdir("tasks").unwrap();
            fs::rename(&other, destination.path().join("moved")).unwrap();
            fs::create_dir(&other).unwrap();
            fs::write(other.join("foreign"), b"keep replacement").unwrap();
        }
        assert_eq!(
            fs::read(other.join("foreign")).unwrap(),
            b"keep replacement"
        );
        assert!(destination.path().join("moved/tasks").is_dir());
    }
    #[test]
    fn personal_create_complete_restart_and_preserve_extensions() {
        let (root, store, id) = setup();
        let task=store.request("tasks.create",json!({"request_id":Uuid::new_v4(),"project_id":id,"title":"  Кириллица ✓  ","extensions":{"custom":{"x":7}}})).unwrap();
        assert_eq!(task["task"]["title"], "Кириллица ✓");
        let done=store.request("tasks.update",json!({"request_id":Uuid::new_v4(),"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"patch":{"status":"done","outcome":"Проверено"}})).unwrap();
        assert_eq!(done["task"]["revision"], 2);
        assert!(done["task"]["completed_at"].is_string());
        assert_eq!(done["task"]["extensions"], task["task"]["extensions"]);
        let again = Store::new(root.path()).unwrap();
        let list = again
            .request("tasks.list", json!({"project_id":id,"include_done":true}))
            .unwrap();
        assert_eq!(list["tasks"][0]["task"], done["task"]);
    }
    #[test]
    fn raw_etag_rejects_external_whitespace_change() {
        let (root, store, id) = setup();
        let task = create(&store, &id, "Original");
        let path = root
            .path()
            .join("personal/.tasks/tasks")
            .join(format!("{}.json", task["task"]["id"].as_str().unwrap()));
        let mut raw = fs::read(&path).unwrap();
        raw.push(b'\n');
        fs::write(&path, &raw).unwrap();
        let e=store.request("tasks.update",json!({"request_id":Uuid::new_v4(),"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"patch":{"status":"done","outcome":"Проверено"}})).unwrap_err();
        assert_eq!(code(e), "CONFLICT");
        assert_eq!(fs::read(path).unwrap(), raw);
    }
    #[test]
    fn idempotency_survives_restart_and_rejects_changed_payload() {
        let (root, store, id) = setup();
        let req = json!({"request_id":Uuid::new_v4(),"project_id":id,"title":"one"});
        let first = store.request("tasks.create", req.clone()).unwrap();
        let second = Store::new(root.path())
            .unwrap()
            .request("tasks.create", req.clone())
            .unwrap();
        assert_eq!(first, second);
        let mut changed = req;
        changed["title"] = json!("two");
        assert_eq!(
            code(store.request("tasks.create", changed).unwrap_err()),
            "IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(
            fs::read_dir(root.path().join("personal/.tasks/tasks"))
                .unwrap()
                .count(),
            1
        );
    }
    #[test]
    fn unknown_tasks_untouched_duplicate_path_and_id_rejected() {
        let (_root, store, _) = setup();
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join(".tasks")).unwrap();
        fs::write(folder.path().join(".tasks/foreign"), b"keep").unwrap();
        let req = json!({"request_id":Uuid::new_v4(),"path":folder.path()});
        assert!(store.request("projects.connect", req).is_err());
        assert_eq!(
            fs::read_dir(folder.path().join(".tasks")).unwrap().count(),
            1
        );
        let valid = tempfile::tempdir().unwrap();
        let first = store
            .request(
                "projects.connect",
                json!({"request_id":Uuid::new_v4(),"path":valid.path()}),
            )
            .unwrap();
        let twice = store
            .request(
                "projects.connect",
                json!({"request_id":Uuid::new_v4(),"path":valid.path()}),
            )
            .unwrap();
        assert_eq!(first["project_id"], twice["project_id"]);
        let copy = tempfile::tempdir().unwrap();
        fs::create_dir(copy.path().join(".tasks")).unwrap();
        fs::create_dir(copy.path().join(".tasks/tasks")).unwrap();
        fs::copy(
            valid.path().join(".tasks/project.json"),
            copy.path().join(".tasks/project.json"),
        )
        .unwrap();
        assert_eq!(
            code(
                store
                    .request(
                        "projects.connect",
                        json!({"request_id":Uuid::new_v4(),"path":copy.path()})
                    )
                    .unwrap_err()
            ),
            "CONFLICT"
        );
        assert!(!copy.path().join(".tasks/.runtime").exists());
    }
    #[test]
    fn connect_idempotency_mismatch_cannot_initialize_other_folder() {
        let (_root, store, _) = setup();
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        store
            .request("projects.connect", json!({"request_id":id,"path":a.path()}))
            .unwrap();
        assert_eq!(
            code(
                store
                    .request("projects.connect", json!({"request_id":id,"path":b.path()}))
                    .unwrap_err()
            ),
            "IDEMPOTENCY_MISMATCH"
        );
        assert_eq!(fs::read_dir(b.path()).unwrap().count(), 0);
    }
    #[test]
    fn missing_connected_tasks_is_not_recreated() {
        let (_root, store, _) = setup();
        let folder = tempfile::tempdir().unwrap();
        store
            .request(
                "projects.connect",
                json!({"request_id":Uuid::new_v4(),"path":folder.path()}),
            )
            .unwrap();
        fs::rename(
            folder.path().join(".tasks"),
            folder.path().join("saved-tasks"),
        )
        .unwrap();
        assert!(
            store
                .request(
                    "projects.connect",
                    json!({"request_id":Uuid::new_v4(),"path":folder.path()})
                )
                .is_err()
        );
        assert!(!folder.path().join(".tasks").exists());
    }
    #[test]
    fn bad_files_isolated_and_never_rewritten() {
        let (root, store, id) = setup();
        create(&store, &id, "good");
        let dir = root.path().join("personal/.tasks/tasks");
        let bad = dir.join(format!("{}.json", Uuid::new_v4()));
        fs::write(&bad, b"{\"schema_version\":1,\"schema_version\":2}").unwrap();
        let future = dir.join(format!("{}.json", Uuid::new_v4()));
        fs::write(&future, b"{\"schema_version\":99}").unwrap();
        let list = store
            .request("tasks.list", json!({"project_id":id}))
            .unwrap();
        assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(list["diagnostics"].as_array().unwrap().len(), 2);
        assert_eq!(
            fs::read(bad).unwrap(),
            b"{\"schema_version\":1,\"schema_version\":2}"
        );
    }
    #[test]
    fn missing_nullable_and_wrong_filename_invalid() {
        let (root, store, id) = setup();
        let task = create(&store, &id, "task");
        let dir = root.path().join("personal/.tasks/tasks");
        let path = dir.join(format!("{}.json", task["task"]["id"].as_str().unwrap()));
        let mut value = task["task"].clone();
        value.as_object_mut().unwrap().remove("source");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let list = store
            .request("tasks.list", json!({"project_id":id}))
            .unwrap();
        assert!(list["tasks"].as_array().unwrap().is_empty());
        assert_eq!(list["diagnostics"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn locks_busy_and_symlink_task_rejected() {
        let (root, store, id) = setup();
        let task = create(&store, &id, "one");
        let lockfile = open(
            &root.path().join("personal/.tasks/.runtime/write.lock"),
            true,
        )
        .unwrap();
        lockfile.lock().unwrap();
        let began = Instant::now();
        assert_eq!(
            code(
                store
                    .request(
                        "tasks.create",
                        json!({"request_id":Uuid::new_v4(),"project_id":id,"title":"two"})
                    )
                    .unwrap_err()
            ),
            "BUSY"
        );
        assert!(began.elapsed() < Duration::from_secs(7));
        drop(lockfile);
        let path = root
            .path()
            .join("personal/.tasks/tasks")
            .join(format!("{}.json", task["task"]["id"].as_str().unwrap()));
        fs::remove_file(&path).unwrap();
        let external = root.path().join("untouched");
        fs::write(&external, b"private").unwrap();
        symlink(&external, &path).unwrap();
        assert!(
            store
                .request(
                    "tasks.get",
                    json!({"project_id":id,"task_id":task["task"]["id"]})
                )
                .is_err()
        );
        assert_eq!(fs::read(external).unwrap(), b"private");
    }
    #[test]
    fn read_only_project_connects_without_internal_writes() {
        let (_root, store, _) = setup();
        let folder = tempfile::tempdir().unwrap();
        make_project(folder.path(), "readonly".into()).unwrap();
        let dir = folder.path().join(".tasks");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let p = store
            .request(
                "projects.connect",
                json!({"request_id":Uuid::new_v4(),"path":folder.path()}),
            )
            .unwrap();
        assert_eq!(p["availability"], "read_only");
        assert!(!dir.join(".runtime/write.lock").exists());
        assert_eq!(code(store.request("tasks.create",json!({"request_id":Uuid::new_v4(),"project_id":p["project_id"],"title":"no"})).unwrap_err()),"READ_ONLY");
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[test]
    fn receipt_can_contain_large_escaped_description() {
        let (_root, store, id) = setup();
        let req = json!({"request_id":Uuid::new_v4(),"project_id":id,"title":"large","description":"\n".repeat(65536)});
        let first = store.request("tasks.create", req.clone()).unwrap();
        assert_eq!(first, store.request("tasks.create", req).unwrap());
    }
    #[test]
    fn pending_receipt_retries_after_file_commit_without_duplication() {
        let (root, store, id) = setup();
        let req = json!({"request_id":Uuid::new_v4(),"project_id":id,"title":"pending"});
        let first = store.request("tasks.create", req.clone()).unwrap();
        let journal = root.path().join("journal");
        let receipt = fs::read_dir(journal)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut value: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
        value["complete"] = json!(false);
        fs::write(&receipt, serde_json::to_vec(&value).unwrap()).unwrap();
        let second = Store::new(root.path())
            .unwrap()
            .request("tasks.create", req)
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(
            fs::read_dir(root.path().join("personal/.tasks/tasks"))
                .unwrap()
                .count(),
            1
        );
    }
    #[test]
    fn pagination_expires_on_external_change() {
        let (_root, store, id) = setup();
        create(&store, &id, "one");
        create(&store, &id, "two");
        let list = store
            .request("tasks.list", json!({"project_id":id,"limit":1}))
            .unwrap();
        assert!(list["next_cursor"].is_string());
        create(&store, &id, "three");
        assert_eq!(
            code(
                store
                    .request(
                        "tasks.list",
                        json!({"project_id":id,"limit":1,"cursor":list["next_cursor"]})
                    )
                    .unwrap_err()
            ),
            "CURSOR_EXPIRED"
        );
    }
    #[test]
    fn pending_update_before_commit_and_external_conflict() {
        for external_conflict in [false, true] {
            let (root, store, id) = setup();
            let task = create(&store, &id, "before");
            let path = root
                .path()
                .join("personal/.tasks/tasks")
                .join(format!("{}.json", task["task"]["id"].as_str().unwrap()));
            let before = fs::read(&path).unwrap();
            let request_id = Uuid::new_v4();
            let req = json!({"request_id":request_id,"project_id":id,"task_id":task["task"]["id"],"expected_etag":task["etag"],"patch":{"status":"done","outcome":"Проверено"}});
            let result = store.request("tasks.update", req.clone()).unwrap();
            let receipt = root.path().join("journal").join(format!(
                "{}.json",
                hash(format!("owner:tasks.update:{request_id}").as_bytes())
            ));
            let mut value: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
            value["complete"] = json!(false);
            fs::write(&receipt, serde_json::to_vec(&value).unwrap()).unwrap();
            let mut restored = before;
            if external_conflict {
                restored.push(b' ');
            }
            fs::write(&path, &restored).unwrap();
            let retry = Store::new(root.path())
                .unwrap()
                .request("tasks.update", req);
            if external_conflict {
                assert_eq!(code(retry.unwrap_err()), "RECOVERY_REQUIRED");
                assert_eq!(fs::read(&path).unwrap(), restored);
            } else {
                assert_eq!(retry.unwrap(), result);
                let task: Task = decode(strict_json(&fs::read(path).unwrap()).unwrap()).unwrap();
                assert_eq!(task.revision, 2);
                assert_eq!(task.status, TaskStatus::Done);
            }
        }
    }
}
