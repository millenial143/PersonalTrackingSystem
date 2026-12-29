use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use tauri::{
    App, AppHandle, Manager, WebviewWindow, Window, WindowEvent,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

const TRAY_ID: &str = "pts-tray";
const OPEN: &str = "pts-tray-open";
const QUIT: &str = "pts-tray-exit";
const NO_HOST: &str = "Системный трей сейчас недоступен. Окно осталось открытым.";

#[derive(Default)]
struct Visibility {
    generation: AtomicUsize,
    hidden_to_tray: AtomicBool,
    quit_requested: AtomicBool,
}

struct ExitItem(MenuItem<tauri::Wry>);

impl Visibility {
    fn cancel_pending_hide(&self) {
        self.generation.fetch_add(1, Relaxed);
    }

    fn mark_revealed(&self) {
        self.hidden_to_tray.store(false, Relaxed);
    }

    fn generation(&self) -> usize {
        self.generation.load(Relaxed)
    }

    fn check_hide(&self, generation: usize, host: bool) -> Result<(), &'static str> {
        if self.generation() != generation {
            return Err("Сворачивание отменено из-за открытия или закрытия окна.");
        }
        if !host {
            return Err(NO_HOST);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn restore_on_host_loss(&self, generation: usize, host: bool) -> bool {
        !host && self.generation() == generation && self.hidden_to_tray.load(Relaxed)
    }
}

fn main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window("main")
        .ok_or_else(|| "Главное окно недоступно.".into())
}

pub(super) fn show_main_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    let window = main_window(app)?;
    let visibility = app.state::<Visibility>();
    visibility.cancel_pending_hide();
    window.show().map_err(|error| error.to_string())?;
    window.unminimize().map_err(|error| error.to_string())?;
    visibility.mark_revealed();
    let _ = window.set_focus();
    Ok(window)
}

pub(super) fn window_event(window: &Window, event: &WindowEvent) {
    if window.label() == "main"
        && matches!(event, WindowEvent::CloseRequested { .. })
        && let Some(visibility) = window.try_state::<Visibility>()
    {
        visibility.cancel_pending_hide();
    }
}

pub(super) fn setup(app: &mut App) {
    app.manage(Visibility::default());

    #[cfg(target_os = "linux")]
    let Some(_indicator_library) = linux::indicator_library() else {
        eprintln!("Системный трей недоступен: не удалось загрузить AppIndicator.");
        return;
    };

    if let Err(error) = create_tray(app) {
        eprintln!("Системный трей недоступен: {error}");
        return;
    }
    #[cfg(target_os = "linux")]
    linux::watch_host(app.handle().clone());
}

fn create_tray(app: &App) -> tauri::Result<()> {
    let icon = app
        .default_window_icon()
        .ok_or_else(|| tauri::Error::AssetNotFound("icons/icon.png".into()))?;
    let open = MenuItem::with_id(app, OPEN, "Открыть окно", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "Выход", false, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon.clone())
        .menu(&menu)
        .tooltip("Personal Tracking System")
        .on_menu_event(|app, event| {
            let result = match event.id().as_ref() {
                OPEN => show_main_window(app).map(|_| ()),
                QUIT if app
                    .try_state::<ExitItem>()
                    .is_some_and(|item| item.0.is_enabled().unwrap_or(false)) =>
                {
                    show_main_window(app).and_then(|window| {
                        let visibility = app.state::<Visibility>();
                        visibility.quit_requested.store(true, Relaxed);
                        window.close().map_err(|error| {
                            visibility.quit_requested.store(false, Relaxed);
                            error.to_string()
                        })
                    })
                }
                _ => return,
            };
            if let Err(error) = result {
                eprintln!("Действие системного трея: {error}");
            }
        })
        .build(app)?;
    app.manage(ExitItem(quit));
    Ok(())
}

#[tauri::command]
pub(super) fn desktop_tray_available(app: AppHandle) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
}

#[tauri::command]
pub(super) fn take_tray_quit_request(app: AppHandle) -> bool {
    app.state::<Visibility>().quit_requested.swap(false, Relaxed)
}

#[tauri::command]
pub(super) fn set_tray_exit_ready(app: AppHandle, ready: bool) -> Result<(), String> {
    if let Some(item) = app.try_state::<ExitItem>() {
        item.0
            .set_enabled(ready)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn hide_main_to_tray(app: AppHandle) -> Result<(), String> {
    if !desktop_tray_available(app.clone()) {
        return Err(NO_HOST.into());
    }
    let generation = app.state::<Visibility>().generation();
    let (sender, mut receiver) = tauri::async_runtime::channel(1);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        check_host(move |host| {
            let result = hide_window(&handle, generation, host);
            let _ = sender.try_send(result);
        });
    })
    .map_err(|error| error.to_string())?;
    receiver.recv().await.ok_or_else(|| NO_HOST.to_string())?
}

fn hide_window(app: &AppHandle, generation: usize, host: bool) -> Result<(), String> {
    let visibility = app.state::<Visibility>();
    visibility.check_hide(generation, host)?;
    let window = main_window(app)?;
    window.hide().map_err(|error| error.to_string())?;
    visibility.hidden_to_tray.store(true, Relaxed);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn check_host(callback: impl FnOnce(bool) + 'static) {
    callback(true);
}

#[cfg(target_os = "linux")]
use linux::check_host;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use gio::{glib, prelude::*};
    use std::{cell::Cell, rc::Rc, time::Duration};

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";

    pub(super) fn indicator_library() -> Option<libloading::Library> {
        ["libayatana-appindicator3.so.1", "libappindicator3.so.1"]
            .into_iter()
            .find_map(|name| {
                // Confirm a versioned AppIndicator library before the dependency's panicking loader runs.
                unsafe { libloading::Library::new(name) }.ok()
            })
    }

    pub(super) fn check_host(callback: impl FnOnce(bool) + 'static) {
        let cancel = gio::Cancellable::new();
        let deadline = cancel.clone();
        glib::timeout_add_local_once(Duration::from_millis(700), move || deadline.cancel());
        gio::bus_get(
            gio::BusType::Session,
            Some(&cancel.clone()),
            move |connection| {
                let Ok(connection) = connection else {
                    callback(false);
                    return;
                };
                let parameters = (WATCHER, "IsStatusNotifierHostRegistered").to_variant();
                connection.call(
                    Some(WATCHER),
                    "/StatusNotifierWatcher",
                    "org.freedesktop.DBus.Properties",
                    "Get",
                    Some(&parameters),
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    500,
                    Some(&cancel),
                    move |response| {
                        let host = response
                            .ok()
                            .and_then(|value| value.get::<(glib::Variant,)>())
                            .and_then(|(value,)| value.get::<bool>())
                            .unwrap_or(false);
                        callback(host);
                    },
                );
            },
        );
    }

    pub(super) fn watch_host(app: AppHandle) {
        let checking = Rc::new(Cell::new(false));
        glib::timeout_add_local(Duration::from_secs(2), move || {
            let visibility = app.state::<Visibility>();
            if visibility.hidden_to_tray.load(Relaxed) && !checking.replace(true) {
                let generation = visibility.generation();
                let handle = app.clone();
                let checking = checking.clone();
                check_host(move |host| {
                    checking.set(false);
                    if handle
                        .state::<Visibility>()
                        .restore_on_host_loss(generation, host)
                        && let Err(error) = show_main_window(&handle)
                    {
                        eprintln!("Не удалось вернуть окно из системного трея: {error}");
                    }
                });
            }
            glib::ControlFlow::Continue
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_host_never_hides_the_window() {
        let state = Visibility::default();
        assert_eq!(state.check_hide(state.generation(), false), Err(NO_HOST));
        assert!(state.check_hide(state.generation(), true).is_ok());
    }

    #[test]
    fn opening_or_closing_supersedes_an_inflight_hide() {
        let state = Visibility::default();
        let request = state.generation();
        state.cancel_pending_hide();
        assert!(state.check_hide(request, true).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn restore_only_for_the_hidden_window_whose_host_was_lost() {
        let state = Visibility::default();
        let generation = state.generation();
        assert!(!state.restore_on_host_loss(generation, false));
        state.hidden_to_tray.store(true, Relaxed);
        assert!(state.restore_on_host_loss(generation, false));
        assert!(!state.restore_on_host_loss(generation, true));
        state.cancel_pending_hide();
        assert!(!state.restore_on_host_loss(generation, false));
        assert!(state.restore_on_host_loss(state.generation(), false));
        state.mark_revealed();
        assert!(!state.restore_on_host_loss(state.generation(), false));
    }
}
