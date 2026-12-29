use super::{ErrorCode, Paths, access, display, ensure_service, tracker_request};
use pts_domain::{ApiError, ProjectView, Result};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const LIFETIME: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Claimed,
    Opened,
    Blocked,
    Expired,
    DatabaseChanged,
}

impl State {
    fn active(self) -> bool {
        matches!(self, Self::Pending | Self::Claimed)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Pending | Self::Claimed => "pending",
            Self::Opened => "opened",
            Self::Blocked => "blocked",
            Self::Expired => "expired",
            Self::DatabaseChanged => "database_changed",
        }
    }
}

struct Ticket {
    id: Uuid,
    cwd: PathBuf,
    init: bool,
    project_id: Uuid,
    database: String,
    deadline: Instant,
    state: State,
    result_read: bool,
}

#[derive(Default)]
pub(super) struct Activation(Option<Ticket>);

impl Activation {
    pub(super) fn request(&mut self, paths: &Paths, method: &str, params: Value) -> Result<Value> {
        if let Some(ticket) = &mut self.0
            && ticket.state.active()
        {
            if Instant::now() >= ticket.deadline {
                ticket.state = State::Expired;
            } else if access::database_context(paths)? != ticket.database {
                ticket.state = State::DatabaseChanged;
            }
        }
        if method == "desktop.open" {
            return self.open(paths, &params);
        }
        if method == "desktop.peek" {
            return Ok(self
                .0
                .as_ref()
                .filter(|t| t.state == State::Pending)
                .map_or(Value::Null, |t| json!(t.id)));
        }
        if method == "desktop.claim" {
            let Some(ticket) = self.0.as_mut().filter(|t| {
                t.state == State::Pending && params["database"].as_str() == Some(&t.database)
            }) else {
                return Ok(Value::Null);
            };
            ticket.state = State::Claimed;
            return Ok(json!({
                "id": ticket.id,
                "project_id": ticket.project_id,
                "expires_in_ms": ticket.deadline.saturating_duration_since(Instant::now()).as_millis(),
            }));
        }
        let id = uuid(&params)?;
        let ticket = self.0.as_mut().filter(|t| t.id == id).ok_or_else(|| {
            ApiError::new(ErrorCode::NotFound, "Запрос открытия больше не существует")
        })?;
        match method {
            "desktop.result" => {
                ticket.result_read |= !ticket.state.active();
                Ok(json!(ticket.state.name()))
            }
            "desktop.cancel" => {
                if ticket.state.active() {
                    ticket.state = State::Blocked;
                }
                ticket.result_read = true;
                Ok(json!(ticket.state.name()))
            }
            "desktop.validate" | "desktop.finish" => {
                if params["database"].as_str() != Some(&ticket.database) {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "Изменилась выбранная база",
                    ));
                }
                if method == "desktop.validate" {
                    return Ok(json!(ticket.state == State::Claimed));
                }
                let opened = params["opened"]
                    .as_bool()
                    .ok_or_else(|| ApiError::field("opened", "Ожидается результат открытия"))?;
                let next = if opened {
                    State::Opened
                } else {
                    State::Blocked
                };
                if ticket.state == State::Claimed {
                    ticket.state = next;
                } else if ticket.state != next {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "Запрос открытия уже завершён",
                    ));
                }
                Ok(json!(ticket.state.name()))
            }
            _ => Err(ApiError::new(
                ErrorCode::NotFound,
                "Неизвестная команда открытия проекта",
            )),
        }
    }

    fn open(&mut self, paths: &Paths, params: &Value) -> Result<Value> {
        let id = uuid(params)?;
        let init = params["init"]
            .as_bool()
            .ok_or_else(|| ApiError::field("init", "Укажите режим подключения"))?;
        let cwd = params["cwd"]
            .as_str()
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| ApiError::field("cwd", "Укажите абсолютный путь к папке"));
        let cwd =
            fs::canonicalize(cwd?).map_err(|error| ApiError::field("cwd", &display(error)))?;
        let path = cwd
            .to_str()
            .filter(|_| cwd.is_dir())
            .ok_or_else(|| ApiError::field("cwd", "Нужна существующая папка с именем в UTF-8"))?;
        if let Some(ticket) = &self.0 {
            if ticket.id == id {
                if ticket.cwd == cwd && ticket.init == init {
                    return Ok(json!({"connected": false}));
                }
                return Err(ApiError::new(
                    ErrorCode::IdempotencyMismatch,
                    "Параметры запроса открытия изменились",
                ));
            }
            if ticket.state.active() || (!ticket.result_read && Instant::now() < ticket.deadline) {
                return Err(ApiError::new(
                    ErrorCode::Busy,
                    "Другой проект уже открывается",
                ));
            }
        }
        let database = access::database_context(paths)?;
        let store = pts_storage::Store::new(&paths.data)?.for_caller("owner");
        let projects = store.request("projects.list", json!({}))?;
        let projects: Vec<ProjectView> = serde_json::from_value(projects["projects"].clone())
            .map_err(|error| ApiError::new(ErrorCode::IoError, display(error)))?;
        let (project_id, connected) = if let Some(project) = nearest_project(&cwd, &projects) {
            (project.project_id, false)
        } else if init {
            access::prepare_database_bindings(paths)?;
            let project =
                store.request("projects.connect", json!({"request_id": id, "path": path}))?;
            (
                serde_json::from_value::<ProjectView>(project)
                    .map_err(|error| ApiError::new(ErrorCode::IoError, display(error)))?
                    .project_id,
                true,
            )
        } else {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "Текущая папка не входит в подключённый проект. Для подключения выполните pts --init.",
            ));
        };
        self.0 = Some(Ticket {
            id,
            cwd,
            init,
            project_id,
            database,
            deadline: Instant::now() + LIFETIME,
            state: State::Pending,
            result_read: false,
        });
        Ok(json!({"connected": connected}))
    }
}

fn nearest_project<'a>(cwd: &Path, projects: &'a [ProjectView]) -> Option<&'a ProjectView> {
    projects
        .iter()
        .filter(|item| {
            let root = Path::new(&item.canonical_path);
            root.is_absolute()
                && cwd.starts_with(root)
                && !matches!(item.availability, pts_domain::Availability::Unavailable)
                && !item
                    .diagnostics
                    .iter()
                    .any(|d| matches!(d.code, ErrorCode::ProjectUnavailable))
        })
        .max_by_key(|item| Path::new(&item.canonical_path).components().count())
}

fn uuid(params: &Value) -> Result<Uuid> {
    params["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| ApiError::field("id", "Ожидается UUID запроса открытия"))
}

pub(super) fn enqueue(
    data: &Path,
    cwd: &Path,
    init: bool,
    id: Uuid,
) -> std::result::Result<(), String> {
    let exe = match std::env::var_os("APPIMAGE") {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe().map_err(display)?,
    };
    ensure_service(&exe, data)?;
    let cwd = cwd.to_str().ok_or("Путь к папке должен быть в UTF-8")?;
    let response = tracker_request(
        data,
        "desktop.open",
        json!({"cwd": cwd, "init": init, "id": id}),
    )
    .map_err(display)?;
    println!("{response}");
    Ok(())
}

pub(super) fn wait(data: &Path, id: Uuid) -> std::result::Result<(), String> {
    let deadline = Instant::now() + LIFETIME;
    loop {
        let status = tracker_request(data, "desktop.result", json!({"id": id})).map_err(display)?;
        match status.as_str() {
            Some("opened") => return Ok(()),
            Some("blocked") => {
                return Err(
                    "Не удалось открыть проект. Проверьте открытый черновик или окно настроек."
                        .into(),
                );
            }
            Some("database_changed") => return Err("Во время открытия выбрана другая база.".into()),
            Some("pending") if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(150))
            }
            _ => {
                return Err(
                    "Окно не подтвердило открытие проекта. Проверьте окно и версию сборки.".into(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn resolves_nearest_project_and_serializes_one_activation() {
        let host = tempfile::tempdir().unwrap();
        let root = host.path().join("data");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let paths = Paths::new(&root, true).unwrap();
        let store = pts_storage::Store::new(&root).unwrap();
        let database = access::database_context(&paths).unwrap();
        let parent = host.path().join("Проект с пробелами");
        let nested = parent.join("nested");
        let child = nested.join("src");
        let sibling = parent.with_file_name("Проект с пробелами-other");
        let alias = host.path().join("alias");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir(&sibling).unwrap();
        symlink(&child, &alias).unwrap();
        for directory in [&parent, &nested] {
            store
                .request(
                    "projects.connect",
                    json!({"request_id": Uuid::new_v4(), "path": directory}),
                )
                .unwrap();
        }
        let mut slot = Activation::default();
        let mut send = |method, params| slot.request(&paths, method, params);
        let id = Uuid::new_v4();
        let args = json!({"id": id, "cwd": alias, "init": true});
        assert!(matches!(
            send(
                "desktop.open",
                json!({"id": id, "cwd": sibling, "init": false})
            )
            .unwrap_err()
            .code,
            ErrorCode::NotFound
        ));
        assert!(!sibling.join(".pts-project.json").exists());
        assert_eq!(
            send("desktop.open", args.clone()).unwrap()["connected"],
            false
        );
        assert_eq!(send("desktop.open", args).unwrap()["connected"], false);
        assert!(matches!(
            send(
                "desktop.open",
                json!({"id": Uuid::new_v4(), "cwd": sibling, "init": true})
            )
            .unwrap_err()
            .code,
            ErrorCode::Busy
        ));
        assert!(
            send("desktop.claim", json!({"database": "wrong"}))
                .unwrap()
                .is_null()
        );
        let claim = send("desktop.claim", json!({"database": database})).unwrap();
        let marker: Value =
            serde_json::from_slice(&fs::read(nested.join(".pts-project.json")).unwrap()).unwrap();
        assert_eq!(claim["project_id"], marker["project_id"]);
        assert_eq!(
            send("desktop.validate", json!({"id": id, "database": database})).unwrap(),
            true
        );
        assert!(
            send("desktop.claim", json!({"database": database}))
                .unwrap()
                .is_null()
        );
        assert_eq!(
            send("desktop.result", json!({"id": id})).unwrap(),
            "pending"
        );
        assert_eq!(
            send(
                "desktop.finish",
                json!({"id": id, "database": database, "opened": true})
            )
            .unwrap(),
            "opened"
        );
        assert!(matches!(
            send(
                "desktop.open",
                json!({"id": Uuid::new_v4(), "cwd": sibling, "init": true})
            )
            .unwrap_err()
            .code,
            ErrorCode::Busy
        ));
        assert_eq!(send("desktop.result", json!({"id": id})).unwrap(), "opened");
        let next = Uuid::new_v4();
        assert_eq!(
            send(
                "desktop.open",
                json!({"id": next, "cwd": sibling, "init": true})
            )
            .unwrap()["connected"],
            true
        );
        assert!(sibling.join(".pts-project.json").is_file());
        store.request("database.create", json!({"path": root.join("other.sqlite3"), "request_id": Uuid::new_v4(), "expected_database": database})).unwrap();
        assert_eq!(
            send("desktop.result", json!({"id": next})).unwrap(),
            "database_changed"
        );
        assert!(
            send("desktop.claim", json!({"database": database}))
                .unwrap()
                .is_null()
        );
    }

    #[test]
    fn expired_claim_cannot_be_confirmed() {
        let host = tempfile::tempdir().unwrap();
        fs::set_permissions(host.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let paths = Paths::new(host.path(), true).unwrap();
        let id = Uuid::new_v4();
        let mut slot = Activation(Some(Ticket {
            id,
            cwd: host.path().into(),
            database: "db".into(),
            init: false,
            project_id: Uuid::new_v4(),
            deadline: Instant::now(),
            state: State::Claimed,
            result_read: false,
        }));
        assert_eq!(
            slot.request(
                &paths,
                "desktop.validate",
                json!({"id": id, "database": "db"})
            )
            .unwrap(),
            false
        );
        assert!(
            slot.request(
                &paths,
                "desktop.finish",
                json!({"id": id, "database": "db", "opened": true})
            )
            .is_err()
        );
        assert_eq!(
            slot.request(&paths, "desktop.result", json!({"id": id}))
                .unwrap(),
            "expired"
        );
    }
}
