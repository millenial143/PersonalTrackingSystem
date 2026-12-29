use std::{ffi::OsString, path::PathBuf, thread, time::Duration};

use serde_json::{Value, json};
use tauri::{Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

mod appearance;
mod external_launch;
mod tray;

struct TrackerState {
    data_dir: PathBuf,
    executable: PathBuf,
}

#[tauri::command]
async fn project_activation(
    state: State<'_, TrackerState>,
    action: String,
    params: Value,
) -> Result<Value, Value> {
    let method = match action.as_str() {
        "claim" => "desktop.claim",
        "validate" => "desktop.validate",
        "finish" => "desktop.finish",
        _ => return Err(bridge_error("Неизвестная команда открытия проекта")),
    };
    let root = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pts_service::tracker_request(&root, method, params).map_err(|error| {
            serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка службы"))
        })
    })
    .await
    .map_err(|error| bridge_error(format!("Ошибка открытия проекта: {error}")))?
}

fn watch_project_activation(app: tauri::AppHandle, root: PathBuf) {
    thread::spawn(move || {
        let mut last = String::new();
        loop {
            if let Ok(value) = pts_service::tracker_request(&root, "desktop.peek", json!({}))
                && let Some(id) = value.as_str().filter(|id| *id != last)
            {
                last = id.into();
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Ok(window) = tray::show_main_window(&handle) {
                        let _ = window.emit("pts-project-activation", ());
                    }
                });
            }
            thread::sleep(Duration::from_millis(750));
        }
    });
}

#[tauri::command]
async fn desktop_appearance(state: State<'_, TrackerState>) -> Result<Value, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || appearance::load(&data_dir))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn sync_request(
    state: State<'_, TrackerState>,
    expected_database: String,
    method: String,
    params: Value,
) -> Result<Value, Value> {
    let root = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pts_service::sync::request(&root, &expected_database, &method, params).map_err(|error| {
            serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка синхронизации"))
        })
    })
    .await
    .map_err(|_| bridge_error("Ошибка фоновой синхронизации"))?
}

fn bridge_error(message: impl Into<String>) -> Value {
    json!({"code":"INTEGRATION_UNAVAILABLE", "message":message.into(), "field_errors":{}, "retryable":true, "request_id":null, "current":null})
}

#[tauri::command]
async fn tracker_bootstrap(
    state: State<'_, TrackerState>,
    expected_database: Option<String>,
) -> Result<Value, Value> {
    let data_dir = state.data_dir.clone();
    let executable = state.executable.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pts_service::ensure_service(&executable, &data_dir).map_err(bridge_error)?;
        let params = expected_database
            .map_or_else(|| json!({}), |context| json!({"expected_database":context}));
        pts_service::tracker_request(&data_dir, "projects.list", params).map_err(|error| {
            serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка службы"))
        })
    })
    .await
    .map_err(|error| bridge_error(format!("Ошибка фоновой операции: {error}")))?
}

fn interface_method_allowed(method: &str) -> bool {
    matches!(
        method,
        "projects.list"
            | "projects.connect"
            | "tasks.list"
            | "tasks.get"
            | "tasks.create"
            | "tasks.update"
            | "tasks.move"
            | "tasks.delete"
            | "tasks.reorder"
            | "dashboard.get"
            | "database.get"
            | "database.create"
            | "database.open"
            | "database.export"
            | "instructions.get"
            | "instructions.update"
            | "instructions.status"
            | "instructions.apply"
            | "instructions.v2.get"
            | "instructions.v2.preview"
            | "instructions.v2.save"
            | "instructions.v2.inspect"
            | "instructions.v2.publish"
            | "access.list"
            | "access.create"
            | "access.update"
            | "access.revoke"
    )
}

#[tauri::command]
async fn tracker_request(
    method: String,
    params: Value,
    state: State<'_, TrackerState>,
) -> Result<Value, Value> {
    if !interface_method_allowed(&method) {
        return Err(
            json!({"code":"ACCESS_DENIED", "message":"Эта операция недоступна в интерфейсе", "field_errors":{}, "retryable":false, "request_id":null, "current":null}),
        );
    }
    let data_dir = state.data_dir.clone();
    let executable = state.executable.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Database recovery must work even when project bootstrap cannot read
        // a missing or invalid selected database.
        if method.starts_with("database.") {
            pts_service::ensure_service(&executable, &data_dir).map_err(bridge_error)?;
        }
        pts_service::tracker_request(&data_dir, &method, params).map_err(|error| {
            serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка службы"))
        })
    })
    .await
    .map_err(|error| bridge_error(format!("Ошибка фоновой операции: {error}")))?
}

fn configuration(
    executable: &std::path::Path,
    data_dir: &std::path::Path,
    profile_id: &str,
) -> Value {
    json!({"mcpServers":{"personal-tracking-system":{
        "command": executable,
        "args": ["--pts-cli", "mcp", "--profile", profile_id, "--data-dir", data_dir.to_string_lossy()]
    }}})
}

#[tauri::command]
async fn agent_configuration(
    state: State<'_, TrackerState>,
    profile_id: String,
    expected_database: Option<String>,
) -> Result<String, Value> {
    let data_dir = state.data_dir.clone();
    let executable = state.executable.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let params = expected_database
            .map_or_else(|| json!({}), |context| json!({"expected_database":context}));
        let profiles =
            pts_service::tracker_request(&data_dir, "access.list", params).map_err(|error| {
                serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка службы"))
            })?;
        if !profiles["profiles"].as_array().is_some_and(|profiles| {
            profiles
                .iter()
                .any(|view| view["profile"]["id"].as_str() == Some(profile_id.as_str()))
        }) {
            return Err(bridge_error("Профиль доступа не найден"));
        }
        serde_json::to_string_pretty(&configuration(&executable, &data_dir, &profile_id))
            .map_err(|error| bridge_error(error.to_string()))
    })
    .await
    .map_err(|error| bridge_error(error.to_string()))?
}

#[tauri::command]
async fn agent_test_service(state: State<'_, TrackerState>) -> Result<Value, Value> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        pts_service::get_status(&data_dir)
            .map(|status| json!({"service_version": status.service_version}))
            .map_err(bridge_error)
    })
    .await
    .map_err(|error| bridge_error(error.to_string()))?
}

#[tauri::command]
async fn choose_project_folder(app: tauri::AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Выберите папку проекта")
            .blocking_pick_folder()
            .map(|file| {
                let path = file
                    .into_path()
                    .map_err(|error| format!("Некорректный путь: {error}"))?;
                path.into_os_string()
                    .into_string()
                    .map_err(|_| "Путь должен быть в UTF-8".to_string())
            })
            .transpose()
    })
    .await
    .map_err(|error| format!("Не удалось открыть выбор папки: {error}"))?
}

fn checked_project_folder(view: &Value, project_id: &str) -> Result<PathBuf, Value> {
    if view["project_id"].as_str() != Some(project_id) {
        return Err(bridge_error("Служба вернула другой проект"));
    }
    if view["diagnostics"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item["code"] == "PROJECT_UNAVAILABLE")
    }) {
        return Err(bridge_error(
            "Папка проекта недоступна или её маркер изменился. Подключите актуальную папку",
        ));
    }
    let path = PathBuf::from(view["canonical_path"].as_str().unwrap_or(""));
    if path.as_os_str().is_empty() {
        return Err(bridge_error("У личного проекта нет папки"));
    }
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| bridge_error(format!("Папка проекта недоступна: {error}")))?;
    if !path.is_absolute()
        || !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || path
            .canonicalize()
            .map_err(|error| bridge_error(error.to_string()))?
            != path
    {
        return Err(bridge_error(
            "Папка проекта перемещена или недоступна. Подключите актуальную папку",
        ));
    }
    Ok(path)
}

fn folder_command(path: &std::path::Path) -> std::process::Command {
    external_launch::folder_command(path)
}

#[tauri::command]
async fn open_project_terminal(
    state: State<'_, TrackerState>,
    project_id: String,
    expected_database: Option<String>,
    command: Option<String>,
    keep_open: Option<bool>,
) -> Result<(), Value> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let context = expected_database
            .filter(|value| !value.is_empty())
            .ok_or_else(|| bridge_error("Обновите выбранную базу перед открытием терминала"))?;
        let view = pts_service::tracker_request(
            &data_dir,
            "projects.get",
            json!({"project_id":project_id,"expected_database":context}),
        )
        .map_err(|error| {
            serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка службы"))
        })?;
        let path = checked_project_folder(&view, &project_id)?;
        let mut terminal = external_launch::terminal_command(&path).map_err(bridge_error)?;
        if let Some(script) = command {
            external_launch::terminal_action(&mut terminal, &script, keep_open.unwrap_or(false))
                .map_err(bridge_error)?;
        }
        let mut child = terminal
            .spawn()
            .map_err(|error| bridge_error(format!("Не удалось открыть терминал: {error}")))?;
        // Reap the GUI child without waiting for the user to close their terminal.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    })
    .await
    .map_err(|error| bridge_error(error.to_string()))?
}

#[tauri::command]
async fn open_project_folder(
    state: State<'_, TrackerState>,
    project_id: String,
    expected_database: Option<String>,
) -> Result<(), Value> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let context = expected_database
            .filter(|value| !value.is_empty())
            .ok_or_else(|| bridge_error("Обновите выбранную базу перед открытием папки"))?;
        let view = pts_service::tracker_request(
            &data_dir,
            "projects.get",
            json!({"project_id":project_id,"expected_database":context}),
        )
        .map_err(|error| {
            serde_json::to_value(error).unwrap_or_else(|_| bridge_error("Ошибка службы"))
        })?;
        let path = checked_project_folder(&view, &project_id)?;
        let status = folder_command(&path).status().map_err(|error| {
            bridge_error(format!("Не удалось открыть файловый менеджер: {error}"))
        })?;
        if !status.success() {
            return Err(bridge_error(
                "Файловый менеджер не смог открыть папку проекта",
            ));
        }
        Ok(())
    })
    .await
    .map_err(|error| bridge_error(error.to_string()))?
}

#[tauri::command]
async fn choose_database_file(
    app: tauri::AppHandle,
    mode: String,
) -> Result<Option<String>, String> {
    if !matches!(
        mode.as_str(),
        "create" | "open" | "export" | "server-backup"
    ) {
        return Err("Неизвестный режим выбора базы".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let backup = mode == "server-backup";
        let picker = if backup {
            app.dialog().file().add_filter("Архив PTS", &["tar"])
        } else {
            app.dialog().file().add_filter(
                "База Personal Tracking System",
                &["sqlite3", "sqlite", "db"],
            )
        };
        let selected = match mode.as_str() {
            "server-backup" => picker
                .set_title("Сохранить резервную копию сервера")
                .set_file_name("pts-server-backup.tar")
                .blocking_save_file(),
            "open" => picker.set_title("Открыть базу задач").blocking_pick_file(),
            "create" => picker
                .set_title("Создать базу задач")
                .set_file_name("tasks.sqlite3")
                .blocking_save_file(),
            _ => picker
                .set_title("Сохранить копию базы")
                .set_file_name("tasks-copy.sqlite3")
                .blocking_save_file(),
        };
        selected
            .map(|file| {
                file.into_path()
                    .map_err(|error| format!("Некорректный путь: {error}"))?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| "Путь должен быть в UTF-8".to_string())
            })
            .transpose()
    })
    .await
    .map_err(|error| format!("Не удалось открыть выбор файла: {error}"))?
}

#[tauri::command]
async fn choose_diary_transcript(app: tauri::AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Выберите файл расшифровки")
            .add_filter("Расшифровка", &["txt"])
            .blocking_pick_file()
            .map(|file| {
                file.into_path()
                    .ok()
                    .as_deref()
                    .and_then(std::path::Path::file_name)
                    .and_then(std::ffi::OsStr::to_str)
                    .map(str::to_owned)
                    .ok_or_else(|| "Не удалось прочитать имя файла расшифровки".to_string())
            })
            .transpose()
    })
    .await
    .map_err(|error| format!("Не удалось открыть выбор файла: {error}"))?
}

fn main() {
    let mut arguments: Vec<OsString> = std::env::args_os().collect();
    if arguments
        .get(1)
        .is_some_and(|arg| arg == "--pts-cli" || arg == "--ltt-cli")
    {
        arguments.remove(1);
        if let Err(error) = pts_service::run_cli(arguments) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = pts_service::default_data_dir().map_err(std::io::Error::other)?;
            let executable = match std::env::var_os("APPIMAGE") {
                Some(path) => {
                    let path = PathBuf::from(path);
                    if !path.is_absolute() || !path.is_file() {
                        return Err(
                            "APPIMAGE должен указывать на существующий абсолютный путь".into()
                        );
                    }
                    path
                }
                None => std::env::current_exe()?,
            };
            app.manage(TrackerState {
                data_dir: data_dir.clone(),
                executable,
            });
            tray::setup(app);
            watch_project_activation(app.handle().clone(), data_dir);
            Ok(())
        })
        .on_window_event(tray::window_event)
        .invoke_handler(tauri::generate_handler![
            tray::desktop_tray_available,
            tray::set_tray_exit_ready,
            tray::hide_main_to_tray,
            tray::take_tray_quit_request,
            desktop_appearance,
            sync_request,
            tracker_bootstrap,
            tracker_request,
            project_activation,
            agent_configuration,
            agent_test_service,
            choose_project_folder,
            open_project_folder,
            open_project_terminal,
            choose_database_file,
            choose_diary_transcript
        ])
        .run(tauri::generate_context!())
        .expect("Не удалось запустить окно Personal Tracking System");
}

#[cfg(test)]
mod tests {
    #[test]
    fn overview_is_readable_without_exposing_other_service_commands() {
        assert!(super::interface_method_allowed("dashboard.get"));
        assert!(super::interface_method_allowed("tasks.update"));
        assert!(super::interface_method_allowed("tasks.delete"));
        assert!(super::interface_method_allowed("database.open"));
        assert!(super::interface_method_allowed("instructions.apply"));
        assert!(!super::interface_method_allowed("files.write"));
        assert!(!super::interface_method_allowed("service.stop"));
        assert!(!super::interface_method_allowed("data.move"));
        assert!(!super::interface_method_allowed("unknown"));
    }
    use super::*;
    #[test]
    fn folder_open_uses_one_literal_argument_and_rejects_personal_or_wrong_project() {
        let path = std::path::Path::new("/tmp/Проект с пробелами;$(touch no)");
        let command = folder_command(path);
        assert_eq!(
            std::path::Path::new(command.get_program())
                .file_name()
                .unwrap(),
            "xdg-open"
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![path.as_os_str()]
        );
        assert!(
            checked_project_folder(&json!({"project_id":"one","canonical_path":""}), "one")
                .is_err()
        );
        assert!(
            checked_project_folder(
                &json!({"project_id":"other","canonical_path":"/tmp"}),
                "one"
            )
            .is_err()
        );
    }
    #[test]
    fn folder_open_rejects_missing_files_and_symlinks() {
        let root = std::env::temp_dir().join(format!(
            "pts-open-folder-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let view = |path: &std::path::Path| json!({"project_id":"one","canonical_path":path});
        assert_eq!(checked_project_folder(&view(&root), "one").unwrap(), root);
        let file = root.join("file");
        std::fs::write(&file, "text").unwrap();
        assert!(checked_project_folder(&view(&file), "one").is_err());
        assert!(checked_project_folder(&view(&root.join("missing")), "one").is_err());
        let link = root.join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert!(checked_project_folder(&view(&link), "one").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn client_configuration_keeps_paths_as_arguments_and_contains_no_credential() {
        let config = configuration(
            std::path::Path::new("/home/user/Мои приложения/Personal Tracking System.AppImage"),
            std::path::Path::new("/home/user/Мои данные"),
            "79b85c73-2137-4550-9da2-e1b3e87d56fc",
        );
        let server = &config["mcpServers"]["personal-tracking-system"];
        assert_eq!(
            server["command"],
            "/home/user/Мои приложения/Personal Tracking System.AppImage"
        );
        assert_eq!(
            server["args"],
            json!([
                "--pts-cli",
                "mcp",
                "--profile",
                "79b85c73-2137-4550-9da2-e1b3e87d56fc",
                "--data-dir",
                "/home/user/Мои данные"
            ])
        );
        assert_eq!(server.as_object().unwrap().len(), 2);
        assert!(server.get("env").is_none());
    }
}
