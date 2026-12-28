//! Host desktop applications must not inherit the AppImage's bundled libraries.
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn host_environment(mut vars: BTreeMap<OsString, OsString>) -> BTreeMap<OsString, OsString> {
    let appdir = vars
        .get(&OsString::from("APPDIR"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.parent().is_some());
    if let Some(appdir) = &appdir {
        for key in [
            "PATH",
            "LD_LIBRARY_PATH",
            "PYTHONPATH",
            "QT_PLUGIN_PATH",
            "QML2_IMPORT_PATH",
            "XDG_DATA_DIRS",
            "GST_PLUGIN_SYSTEM_PATH",
            "GST_PLUGIN_SYSTEM_PATH_1_0",
        ] {
            if let Some(value) = vars.get(&OsString::from(key)) {
                let paths: Vec<_> = std::env::split_paths(value)
                    .filter(|path| !path.starts_with(appdir))
                    .collect();
                if paths.is_empty() {
                    vars.remove(&OsString::from(key));
                } else if let Ok(value) = std::env::join_paths(paths) {
                    vars.insert(key.into(), value);
                }
            }
        }
        // Python prefix variables are not search paths: keeping only half of
        // PYTHONHOME (prefix:exec_prefix) still breaks the host interpreter.
        for key in [
            "PYTHONHOME",
            "PYTHONUSERBASE",
            "PYTHONEXECUTABLE",
            "__PYVENV_LAUNCHER__",
        ] {
            if vars.get(&OsString::from(key)).is_some_and(|value| {
                std::env::split_paths(value).any(|path| path.starts_with(appdir))
            }) {
                vars.remove(&OsString::from(key));
            }
        }
        for key in [
            "GTK_DATA_PREFIX",
            "GSETTINGS_SCHEMA_DIR",
            "GI_TYPELIB_PATH",
            "GIO_MODULE_DIR",
            "GTK_EXE_PREFIX",
            "GTK_PATH",
            "GTK_IM_MODULE_FILE",
            "GDK_PIXBUF_MODULE_FILE",
            "LD_PRELOAD",
            "SHELL",
        ] {
            if vars.get(&OsString::from(key)).is_some_and(|value| {
                value
                    .to_string_lossy()
                    .contains(appdir.to_string_lossy().as_ref())
            }) {
                vars.remove(&OsString::from(key));
            }
        }
        // The bundled GTK hook forces Adwaita; external applications use host theme.
        vars.remove(&OsString::from("GTK_THEME"));
    }
    for key in ["APPDIR", "APPIMAGE", "ARGV0"] {
        vars.remove(&OsString::from(key));
    }
    let mut paths: Vec<PathBuf> = vars
        .get(&OsString::from("PATH"))
        .map(|value| {
            std::env::split_paths(value)
                .filter(|path| !path.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        paths.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    }
    if let Some(home) = vars.get(&OsString::from("HOME")) {
        let local = PathBuf::from(home).join(".local/bin");
        if local.is_absolute() && !paths.contains(&local) {
            paths.insert(0, local);
        }
    }
    if let Ok(path) = std::env::join_paths(paths) {
        vars.insert("PATH".into(), path);
    }
    vars
}

fn executable(program: &str, vars: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    let path = Path::new(program);
    let usable = |path: &Path| {
        path.is_file()
            && path
                .metadata()
                .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    };
    if path.is_absolute() {
        return usable(path).then(|| path.to_path_buf());
    }
    if path.components().count() != 1 {
        return None;
    }
    std::env::split_paths(vars.get(&OsString::from("PATH"))?)
        .map(|root| root.join(path))
        .find(|path| usable(path))
}

fn configure(command: &mut Command, path: &Path, vars: &BTreeMap<OsString, OsString>) {
    command
        .env_clear()
        .envs(vars)
        .current_dir(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
}

pub(super) fn folder_command(path: &Path) -> Command {
    let vars = host_environment(std::env::vars_os().collect());
    let mut command = Command::new(
        executable("xdg-open", &vars).unwrap_or_else(|| PathBuf::from("/usr/bin/xdg-open")),
    );
    configure(&mut command, path, &vars);
    command.arg(path);
    command
}

fn kde_terminal(vars: &BTreeMap<OsString, OsString>) -> Option<String> {
    let config = vars
        .get(&OsString::from("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| {
            vars.get(&OsString::from("HOME"))
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    let text = std::fs::read_to_string(config.join("kdeglobals")).ok()?;
    let mut general = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            general = line == "[General]";
        } else if general && let Some(value) = line.strip_prefix("TerminalApplication=") {
            // A terminal executable, never an interpolated shell command.
            if !value.is_empty() && !value.chars().any(char::is_whitespace) {
                return Some(value.into());
            }
        }
    }
    None
}

fn terminal_with_environment(
    path: &Path,
    vars: BTreeMap<OsString, OsString>,
) -> Result<Command, String> {
    if let Some(program) = executable("xdg-terminal-exec", &vars) {
        let mut command = Command::new(program);
        configure(&mut command, path, &vars);
        let mut directory = OsString::from("--dir=");
        directory.push(path);
        command.arg(directory);
        return Ok(command);
    }
    let kde = vars
        .get(&OsString::from("XDG_CURRENT_DESKTOP"))
        .is_some_and(|value| {
            value
                .to_string_lossy()
                .split(':')
                .any(|name| name.eq_ignore_ascii_case("KDE"))
        });
    let configured = kde.then(|| kde_terminal(&vars)).flatten();
    let fallback = if kde {
        ["konsole", "x-terminal-emulator"]
    } else {
        ["x-terminal-emulator", "gnome-terminal"]
    };
    let program = configured.as_deref().and_then(|name| executable(name, &vars))
        .or_else(|| fallback.into_iter().find_map(|name| executable(name, &vars)))
        .ok_or_else(|| "Не найден системный терминал. Установите xdg-terminal-exec или настройте терминал рабочего стола.".to_owned())?;
    let mut command = Command::new(&program);
    configure(&mut command, path, &vars);
    match program.file_name().and_then(|value| value.to_str()) {
        Some("konsole") => {
            command.args(["--separate", "--workdir"]).arg(path);
        }
        Some("gnome-terminal") => {
            let mut arg = OsString::from("--working-directory=");
            arg.push(path);
            command.arg(arg);
        }
        _ => {} // Other launchers inherit the checked working directory.
    }
    Ok(command)
}

pub(super) fn terminal_command(path: &Path) -> Result<Command, String> {
    terminal_with_environment(path, host_environment(std::env::vars_os().collect()))
}

pub(super) fn terminal_action(
    terminal: &mut Command,
    script: &str,
    keep_open: bool,
) -> Result<(), String> {
    if script.trim().is_empty() || script.len() > 16384 || script.contains('\0') {
        return Err("Команда пуста или превышает допустимый размер.".into());
    }
    let exe = Path::new(terminal.get_program());
    let actual = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let separator = match (
        exe.file_name().and_then(|name| name.to_str()),
        actual.file_name().and_then(|name| name.to_str()),
    ) {
        (Some("xdg-terminal-exec" | "gnome-terminal"), _)
        | (_, Some("gnome-terminal" | "gnome-terminal.wrapper")) => "--",
        _ => "-e",
    };
    terminal.arg(separator);
    if keep_open {
        terminal.args([
            "/bin/sh",
            "-c",
            "/bin/sh -c \"$1\"; status=$?; printf '\\nКод завершения: %s\\n' \"$status\"; exec /bin/sh -i",
            "pts-terminal",
            script,
        ]);
    } else {
        terminal.args(["/bin/sh", "-c", script]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_action_keeps_the_script_a_single_shell_argument() {
        let script = "printf '%s' \"foo; bar\"";
        for (terminal, separator) in [
            ("konsole", "-e"),
            ("xdg-terminal-exec", "--"),
            ("gnome-terminal", "--"),
        ] {
            for keep_open in [false, true] {
                let mut launch = Command::new(terminal);
                terminal_action(&mut launch, script, keep_open).unwrap();
                let args = launch.get_args().collect::<Vec<_>>();
                assert_eq!(&args[..3], &[separator, "/bin/sh", "-c"]);
                assert_eq!(args.last().unwrap(), &script);
                assert_eq!(args.len(), if keep_open { 6 } else { 4 });
            }
        }
    }

    #[test]
    fn host_environment_removes_only_bundle_paths_and_keeps_session_and_user_commands() {
        let input = [
            ("APPDIR", "/tmp/.mount_pts"),
            ("APPIMAGE", "/home/me/PTS.AppImage"),
            ("PATH", "/tmp/.mount_pts/usr/bin:/usr/bin:/opt/tools/bin"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_pts/usr/lib:/opt/cuda/lib64"),
            ("GIO_MODULE_DIR", "/tmp/.mount_pts/usr/lib/gio/modules"),
            ("XDG_DATA_DIRS", "/tmp/.mount_pts/usr/share:/usr/share"),
            ("HOME", "/home/me"),
            ("DISPLAY", ":1"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
        let vars = host_environment(input);
        assert_eq!(
            vars.get(&OsString::from("PATH")).unwrap(),
            "/home/me/.local/bin:/usr/bin:/opt/tools/bin"
        );
        assert_eq!(
            vars.get(&OsString::from("LD_LIBRARY_PATH")).unwrap(),
            "/opt/cuda/lib64"
        );
        assert_eq!(
            vars.get(&OsString::from("XDG_DATA_DIRS")).unwrap(),
            "/usr/share"
        );
        assert_eq!(vars.get(&OsString::from("DISPLAY")).unwrap(), ":1");
        assert!(vars.contains_key(&OsString::from("DBUS_SESSION_BUS_ADDRESS")));
        assert!(!vars.contains_key(&OsString::from("GIO_MODULE_DIR")));
        assert!(!vars.contains_key(&OsString::from("APPIMAGE")));
    }

    #[test]
    fn terminal_directory_is_one_literal_option_not_shell_code() {
        let temp = std::env::temp_dir().join(format!("pts-terminal-test-{}", std::process::id()));
        std::fs::create_dir_all(&temp).unwrap();
        let program = temp.join("xdg-terminal-exec");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let vars = [(OsString::from("PATH"), temp.as_os_str().to_owned())]
            .into_iter()
            .collect();
        let path = Path::new("/tmp/Проект с пробелами;$(touch no)");
        let command = terminal_with_environment(path, vars).unwrap();
        assert_eq!(command.get_program(), program.as_os_str());
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            vec![OsString::from(format!("--dir={}", path.display()))]
        );
        assert_eq!(command.get_current_dir(), Some(path));
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn host_python_starts_after_bundle_prefixes_are_removed() {
        let input = [
            ("APPDIR", "/tmp/.mount_pts"),
            ("APPIMAGE", "/home/me/PTS.AppImage"),
            ("PATH", "/tmp/.mount_pts/usr/bin:/usr/bin:/bin"),
            ("PYTHONHOME", "/tmp/.mount_pts/usr/"),
            ("PYTHONPATH", "/tmp/.mount_pts/usr/lib/python3.14"),
            ("PYTHONUSERBASE", "/tmp/.mount_pts/usr/"),
            ("PYTHONEXECUTABLE", "/tmp/.mount_pts/usr/bin/python3"),
            ("__PYVENV_LAUNCHER__", "/tmp/.mount_pts/usr/bin/python3"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
        let vars = host_environment(input);
        for key in [
            "PYTHONHOME",
            "PYTHONPATH",
            "PYTHONUSERBASE",
            "PYTHONEXECUTABLE",
            "__PYVENV_LAUNCHER__",
            "APPDIR",
        ] {
            assert!(!vars.contains_key(&OsString::from(key)), "{key}");
        }
        let mut command = Command::new("/usr/bin/python3");
        configure(&mut command, &std::env::temp_dir(), &vars);
        let output = command
            .args(["-c", "import encodings, sys; assert sys.prefix != '/tmp/.mount_pts/usr/'; print('host-python-ok')"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "host-python-ok"
        );
    }

    #[test]
    fn host_python_configuration_is_preserved_and_mixed_bundle_home_is_removed() {
        let input: BTreeMap<OsString, OsString> = [
            ("APPDIR", "/tmp/.mount_pts"),
            ("PYTHONHOME", "/opt/host-python:/opt/host-python-exec"),
            ("PYTHONUSERBASE", "/home/me/.local"),
            ("PYTHONEXECUTABLE", "/opt/venv/bin/python3"),
            ("__PYVENV_LAUNCHER__", "/opt/venv/bin/python3"),
            ("VIRTUAL_ENV", "/opt/venv"),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
        let vars = host_environment(input.clone());
        for key in [
            "PYTHONHOME",
            "PYTHONUSERBASE",
            "PYTHONEXECUTABLE",
            "__PYVENV_LAUNCHER__",
            "VIRTUAL_ENV",
        ] {
            assert_eq!(
                vars.get(&OsString::from(key)),
                input.get(&OsString::from(key)),
                "{key}"
            );
        }
        let mut mixed = input;
        mixed.insert(
            "PYTHONHOME".into(),
            "/opt/host-python:/tmp/.mount_pts/usr".into(),
        );
        assert!(!host_environment(mixed).contains_key(&OsString::from("PYTHONHOME")));
    }
}
