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
