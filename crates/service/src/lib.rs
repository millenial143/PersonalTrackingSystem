mod access;
mod desktop_open;
pub mod mcp;
pub mod sync;
// Local tracker service with authenticated IPC; P01 probe remains diagnostic only.
// The desktop and CLI use the same authenticated socket client. No UI file writes.

use chrono::{SecondsFormat, Utc};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const API_VERSION: u32 = 1;
pub const SERVICE_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_MESSAGE: usize = 1024 * 1024;
const MAX_TEXT: usize = 64 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
pub use pts_domain::ApiError;
use pts_domain::ErrorCode;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProbeRecord {
    pub schema_version: u32,
    pub text: String,
    pub revision: u64,
    pub saved_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeStatus {
    pub api_version: u32,
    pub service_version: String,
    pub service_pid: u32,
    pub data_dir: String,
    pub socket_path: String,
    pub probe: Option<ProbeRecord>,
}

#[derive(Debug, Clone)]
struct Paths {
    data: PathBuf,
    runtime: PathBuf,
    socket: PathBuf,
    token: PathBuf,
    probe: PathBuf,
}

#[derive(Parser)]
#[command(
    name = "pts",
    version,
    about = "Personal Tracking System stage 1 diagnostic service"
)]
struct Cli {
    #[command(subcommand)]
    command: CliCommand,
}

#[derive(Subcommand)]
enum CliCommand {
    #[command(hide = true)]
    DesktopOpen {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        cwd: PathBuf,
        #[arg(long)]
        id: uuid::Uuid,
        #[arg(long)]
        init: bool,
    },
    #[command(hide = true)]
    DesktopOpenWait {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        id: uuid::Uuid,
    },
    #[command(hide = true)]
    DesktopOpenCancel {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        id: uuid::Uuid,
    },
    Mcp {
        #[arg(long)]
        profile: String,
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    Service {
        #[arg(long)]
        data_dir: PathBuf,
    },
    Status {
        #[arg(long)]
        data_dir: PathBuf,
    },
    WriteProbe {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        text: String,
    },
    Request {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long)]
        method: String,
        #[arg(long)]
        params: String,
    },
    Stop {
        #[arg(long)]
        data_dir: PathBuf,
    },
}

/// Full argv, including argv[0]. Both the packaged application and `pts` may use
/// the `--pts-cli` dispatch marker so an AppImage can invoke its headless mode.
pub fn run_cli(mut args: Vec<OsString>) -> Result<(), String> {
    if args
        .get(1)
        .is_some_and(|arg| arg == "--pts-cli" || arg == "--ltt-cli")
    {
        args.remove(1);
    }
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) if error.exit_code() == 0 => {
            print!("{error}");
            return Ok(());
        }
        Err(error) => return Err(error.to_string()),
    };
    match cli.command {
        CliCommand::DesktopOpen {
            data_dir,
            cwd,
            id,
            init,
        } => desktop_open::enqueue(&data_dir, &cwd, init, id),
        CliCommand::DesktopOpenWait { data_dir, id } => desktop_open::wait(&data_dir, id),
        CliCommand::DesktopOpenCancel { data_dir, id } => {
            tracker_request(&data_dir, "desktop.cancel", json!({"id": id}))
                .map(|_| ())
                .map_err(display)
        }
        CliCommand::Mcp { profile, data_dir } => {
            let executable = std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .unwrap_or(std::env::current_exe().map_err(display)?);
            let data_dir = data_dir.map(Ok).unwrap_or_else(default_data_dir)?;
            mcp::run(&executable, &data_dir, &profile)
        }
        CliCommand::Service { data_dir } => serve(&data_dir),
        CliCommand::Status { data_dir } => print_status(get_status(&data_dir)?),
        CliCommand::WriteProbe { data_dir, text } => print_status(write_probe(&data_dir, &text)?),
        CliCommand::Stop { data_dir } => stop_service(&data_dir),
        CliCommand::Request {
            data_dir,
            method,
            params,
        } => {
            let params = pts_domain::strict_json(params.as_bytes()).map_err(display)?;
            let result = tracker_request(&data_dir, &method, params)
                .map_err(|e| serde_json::to_string(&e).unwrap())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&result).map_err(display)?
            );
            Ok(())
        }
    }
}

fn print_status(status: ProbeStatus) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(&status).map_err(display)?
    );
    Ok(())
}

/// Connect to the existing writer or start a child with detached standard streams.
/// Service lifetime is independent of the desktop window.
pub fn ensure_service(executable: &Path, data_dir: &Path) -> Result<ProbeStatus, String> {
    let paths = Paths::new(data_dir, true)?;
    if let Ok(status) = get_status(&paths.data) {
        return Ok(status);
    }
    let log = safe_open(&paths.data.join("service.log"), true, true)?;
    let mut child = Command::new(executable)
        .arg("--pts-cli")
        .arg("service")
        .arg("--data-dir")
        .arg(&paths.data)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(|e| format!("Не удалось запустить службу: {e}"))?;
    let start = Instant::now();
    let mut last_error = String::new();
    while start.elapsed() < Duration::from_secs(10) {
        match get_status(&paths.data) {
            Ok(status) => {
                // Reap the service eventually without tying it to the caller's lifetime.
                thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(status);
            }
            Err(error) => last_error = error,
        }
        if let Some(exit) = child.try_wait().map_err(display)? {
            // A competing starter can lose the lock before the winning service is ready.
            if exit.code() != Some(0) {
                thread::sleep(Duration::from_millis(100));
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    // Do not leave our own failed startup lingering. Never terminate an existing writer.
    let _ = child.kill();
    let _ = child.wait();
    Err(format!(
        "Служба не готова за 10 секунд: {last_error}. См. service.log в папке проверки."
    ))
}

pub fn get_status(data_dir: &Path) -> Result<ProbeStatus, String> {
    let paths = Paths::new(data_dir, false)?;
    let result = rpc(&paths, "system.info", json!({}))?;
    validate_status(&paths, result)
}

pub fn write_probe(data_dir: &Path, text: &str) -> Result<ProbeStatus, String> {
    if text.len() > MAX_TEXT {
        return Err("Текст проверки превышает 64 KiB".into());
    }
    let paths = Paths::new(data_dir, false)?;
    let result = rpc(&paths, "probe.write", json!({"text": text}))?;
    validate_status(&paths, result)
}

pub fn stop_service(data_dir: &Path) -> Result<(), String> {
    let paths = Paths::new(data_dir, false)?;
    rpc(&paths, "system.stop", json!({})).map(|_| ())
}

fn validate_status(paths: &Paths, result: Value) -> Result<ProbeStatus, String> {
    let status: ProbeStatus = serde_json::from_value(result).map_err(display)?;
    if status.api_version != API_VERSION || status.service_version != SERVICE_VERSION {
        return Err("Несовместимая версия локальной службы".into());
    }
    if status.data_dir != paths.data.to_string_lossy()
        || status.socket_path != paths.socket.to_string_lossy()
    {
        return Err("Служба относится к другой папке данных".into());
    }
    Ok(status)
}

impl Paths {
    fn new(data_dir: &Path, create: bool) -> Result<Self, String> {
        if create {
            private_dir(data_dir)?;
        }
        let meta = fs::symlink_metadata(data_dir).map_err(display)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err("Папка проверки должна быть обычным каталогом".into());
        }
        let data = data_dir.canonicalize().map_err(display)?;
        let digest = format!("{:x}", Sha256::digest(data.as_os_str().as_encoded_bytes()));
        let current_base = PathBuf::from(format!("/tmp/pts-stage1-{}", uid()));
        let legacy_base = PathBuf::from(format!("/tmp/ltt-stage1-{}", uid()));
        // Reuse an existing installation socket/lock so an old live service is
        // detected through the version handshake instead of starting twice.
        let base = if current_base.join(&digest[..24]).exists()
            || !legacy_base.join(&digest[..24]).exists()
        {
            current_base
        } else {
            legacy_base
        };
        let runtime = base.join(&digest[..24]);
        if create {
            private_dir(&base)?;
            private_dir(&runtime)?;
        }
        let socket = runtime.join("service.sock");
        Ok(Self {
            token: data.join("owner.token"),
            probe: data.join("probe.json"),
            data,
            runtime,
            socket,
        })
    }
}

fn uid() -> u32 {
    // SAFETY: getuid takes no pointers and has no preconditions.
    unsafe { libc::getuid() }
}

fn private_dir(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() || meta.file_type().is_symlink() || meta.uid() != uid() {
                return Err(format!("Небезопасный каталог: {}", path.display()));
            }
            if meta.mode() & 0o077 != 0 {
                return Err(format!(
                    "Каталог должен иметь права 0700: {}",
                    path.display()
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(path).map_err(display)?;
            private_dir(path)
        }
        Err(error) => Err(display(error)),
    }
}

fn safe_open(path: &Path, write: bool, append: bool) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(write)
        .append(append)
        .mode(0o600)
        // O_NONBLOCK ensures opening a substituted FIFO/device cannot block before
        // fstat rejects it below. It has no effect on ordinary regular files.
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    if write {
        options.create(true);
    }
    let file = options.open(path).map_err(display)?;
    let meta = file.metadata().map_err(display)?;
    if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(format!("Небезопасный служебный файл: {}", path.display()));
    }
    Ok(file)
}

fn token(paths: &Paths, create: bool) -> Result<String, String> {
    if !paths.token.try_exists().map_err(display)? && create {
        let secret = random_hex()?;
        atomic_write(&paths.token, secret.as_bytes())?;
    }
    let mut result = String::new();
    safe_open(&paths.token, false, false)?
        .take(65)
        .read_to_string(&mut result)
        .map_err(display)?;
    if result.len() != 64 || !result.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Некорректный локальный credential".into());
    }
    Ok(result)
}

fn random_hex() -> Result<String, String> {
    let mut random = [0u8; 32];
    File::open("/dev/urandom")
        .map_err(display)?
        .read_exact(&mut random)
        .map_err(display)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.try_exists().map_err(display)? {
        safe_open(path, false, false)?;
    } else if fs::symlink_metadata(path).is_ok() {
        return Err("Символическая ссылка вместо файла".into());
    }
    let parent = path.parent().ok_or("Файл без родительского каталога")?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().unwrap().to_string_lossy(),
        &random_hex()?[..16]
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temporary)
        .map_err(display)?;
    let result = (|| {
        file.write_all(bytes).map_err(display)?;
        file.sync_all().map_err(display)?;
        fs::rename(&temporary, path).map_err(display)?;
        File::open(parent)
            .map_err(display)?
            .sync_all()
            .map_err(display)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn read_probe(paths: &Paths) -> Result<Option<ProbeRecord>, String> {
    if !paths.probe.try_exists().map_err(display)? {
        if fs::symlink_metadata(&paths.probe).is_ok() {
            return Err("Символическая ссылка вместо probe.json".into());
        }
        return Ok(None);
    }
    let mut bytes = Vec::new();
    safe_open(&paths.probe, false, false)?
        .take((MAX_MESSAGE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(display)?;
    if bytes.len() > MAX_MESSAGE {
        return Err("Слишком большой probe.json".into());
    }
    let probe: ProbeRecord =
        serde_json::from_slice(&bytes).map_err(|e| format!("Повреждён probe.json: {e}"))?;
    if probe.schema_version != 1
        || probe.revision == 0
        || probe.text.len() > MAX_TEXT
        || chrono::DateTime::parse_from_rfc3339(&probe.saved_at).is_err()
    {
        return Err("Неподдерживаемый или некорректный probe.json".into());
    }
    Ok(Some(probe))
}

fn status(paths: &Paths) -> Result<ProbeStatus, String> {
    Ok(ProbeStatus {
        api_version: API_VERSION,
        service_version: SERVICE_VERSION.into(),
        service_pid: std::process::id(),
        data_dir: paths.data.to_string_lossy().into_owned(),
        socket_path: paths.socket.to_string_lossy().into_owned(),
        probe: read_probe(paths)?,
    })
}

fn serve(data_dir: &Path) -> Result<(), String> {
    let paths = Paths::new(data_dir, true)?;
    let lock = safe_open(&paths.runtime.join("service.lock"), true, false)?;
    lock.try_lock()
        .map_err(|e| format!("Служба уже запущена или lock недоступен: {e}"))?;
    let data_lock = safe_open(&paths.data.join("service.lock"), true, false)?;
    data_lock
        .try_lock()
        .map_err(|e| format!("Папка проверки уже используется: {e}"))?;
    let secret = token(&paths, true)?;
    read_probe(&paths)?; // Do not overwrite corrupt data during startup.
    match fs::symlink_metadata(&paths.socket) {
        Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid() => {
            fs::remove_file(&paths.socket).map_err(display)?
        }
        Ok(_) => return Err("Небезопасный файл вместо сокета".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(display(error)),
    }
    let listener = UnixListener::bind(&paths.socket).map_err(display)?;
    fs::set_permissions(&paths.socket, fs::Permissions::from_mode(0o600)).map_err(display)?;
    let automatic_sync = sync::automatic::Scheduler::start(paths.data.clone());
    let mut activation = desktop_open::Activation::default();
    eprintln!(
        "stage1 service ready pid={} api={API_VERSION}",
        std::process::id()
    );
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                match handle_connection(stream, &paths, &secret, &automatic_sync, &mut activation) {
                    Ok(true) => break,
                    Ok(false) => (),
                    Err(_) => eprintln!("stage1 request rejected"), // No user text or credentials in logs.
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(display(error)),
        }
    }
    fs::remove_file(&paths.socket).map_err(display)?;
    drop(data_lock);
    drop(lock);
    Ok(())
}

fn peer_uid(stream: &UnixStream) -> Result<u32, String> {
    use std::os::fd::AsRawFd;
    let mut credential = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: credential is initialized, length is correct, fd belongs to stream.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credential as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if result != 0 {
        return Err(display(io::Error::last_os_error()));
    }
    Ok(credential.uid)
}

fn handle_connection(
    mut stream: UnixStream,
    paths: &Paths,
    secret: &str,
    automatic_sync: &sync::automatic::Scheduler,
    activation: &mut desktop_open::Activation,
) -> Result<bool, String> {
    if peer_uid(&stream)? != uid() {
        return Err("ACCESS_DENIED".into());
    }
    stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(display)?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(display)?;
    let mut reader = BufReader::new(stream.try_clone().map_err(display)?);
    let auth = read_message(&mut reader)?;
    let auth_id = auth.get("id").cloned().unwrap_or(Value::Null);
    let supplied = auth["params"]["credential"].as_str().unwrap_or("");
    let caller = if supplied == secret {
        None
    } else {
        match access::authenticate(
            paths,
            auth["params"]["profile_id"].as_str().unwrap_or(""),
            supplied,
        ) {
            Ok(profile) => Some(profile.id),
            Err(_) => {
                send_error(&mut stream, auth_id, -32001, "ACCESS_DENIED")?;
                return Ok(false);
            }
        }
    };
    if !valid_request(&auth) || auth["method"] != "session.open" {
        send_error(&mut stream, auth_id, -32001, "ACCESS_DENIED")?;
        return Ok(false);
    }
    send_result(
        &mut stream,
        auth_id,
        json!({"api_version":API_VERSION,"service_version":SERVICE_VERSION,"data_dir":paths.data}),
    )?;
    let request = read_message(&mut reader)?;
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    if !valid_request(&request) {
        send_error(&mut stream, id, -32600, "INVALID_REQUEST")?;
        return Ok(false);
    }
    let method = request["method"].as_str().unwrap();
    if caller.is_none() && method.starts_with("desktop.") {
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        match activation.request(paths, method, params) {
            Ok(value) => {
                if method == "desktop.open" && value["connected"] == true {
                    automatic_sync.changed("projects.connect");
                }
                send_result(&mut stream, id, value)?;
            }
            Err(error) => send_message(
                &mut stream,
                &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":error.message,"data":error}}),
            )?,
        }
        return Ok(false);
    }
    if caller.is_some()
        || method.starts_with("projects.")
        || method.starts_with("tasks.")
        || method.starts_with("access.")
        || method.starts_with("database.")
        || method.starts_with("instructions.")
        || method == "dashboard.get"
    {
        let mut params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let mut current_profile = None;
        let result = (|| {
            if caller.is_none() && matches!(method, "database.open" | "database.create") {
                access::prepare_database_switch(paths)?;
            } else {
                access::prepare_database_bindings(paths)?;
            }
            // UI pins its loaded database. Strip this envelope field before
            // strict domain decoding; stale drafts must never hit another DB.
            if caller.is_none()
                && !method.starts_with("database.")
                && let Some(expected) = params
                    .as_object_mut()
                    .and_then(|object| object.remove("expected_database"))
                && expected.as_str() != Some(access::database_context(paths)?.as_str())
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Открыта другая база. Перезагрузите представление перед сохранением",
                ));
            }
            if let Some(id) = caller {
                current_profile = Some(access::authorize(paths, id, method, &mut params)?);
            }
            if method.starts_with("access.") {
                return access::owner_request(paths, method, params);
            }
            pts_storage::Store::new(&paths.data).and_then(|store| {
                store
                    .for_caller(
                        &caller
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "owner".into()),
                    )
                    .request(method, params)
            })
        })();
        if let Some(id) = caller {
            access::audit(paths, id, result.as_ref().err());
        }
        match result {
            Ok(mut value) => {
                automatic_sync.changed(method);
                if let Some(p) = &current_profile {
                    access::redact(&mut value, p);
                }
                send_result(&mut stream, id, value)?;
            }
            Err(mut error) => {
                if caller.is_some() {
                    access::redact_error(&mut error, current_profile.as_ref());
                }
                send_message(
                    &mut stream,
                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":error.message,"data":error}}),
                )?;
            }
        }
        return Ok(false);
    }
    let result = match method {
        "system.info" => {
            status(paths).and_then(|value| serde_json::to_value(value).map_err(display))
        }
        "probe.write" => {
            let text = request["params"]["text"].as_str();
            match text {
                Some(text) if text.len() <= MAX_TEXT => write_record(paths, text)
                    .and_then(|value| serde_json::to_value(value).map_err(display)),
                _ => Err("VALIDATION_ERROR: text должен быть строкой до 64 KiB".into()),
            }
        }
        "system.stop" => Ok(json!({"stopping":true})),
        _ => {
            send_error(&mut stream, id, -32601, "METHOD_NOT_FOUND")?;
            return Ok(false);
        }
    };
    match result {
        Ok(value) => send_result(&mut stream, id, value)?,
        Err(error) => send_error(&mut stream, id, -32000, &error)?,
    }
    Ok(method == "system.stop")
}

fn write_record(paths: &Paths, text: &str) -> Result<ProbeStatus, String> {
    let previous = read_probe(paths)?;
    let revision = previous
        .map_or(Some(1), |p| p.revision.checked_add(1))
        .ok_or("Исчерпан счётчик revision")?;
    let record = ProbeRecord {
        schema_version: 1,
        text: text.into(),
        revision,
        saved_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    let mut bytes = serde_json::to_vec_pretty(&record).map_err(display)?;
    bytes.push(b'\n');
    atomic_write(&paths.probe, &bytes)?;
    status(paths)
}

fn valid_request(value: &Value) -> bool {
    value["jsonrpc"] == "2.0"
        && value
            .get("id")
            .is_some_and(|id| id.is_string() || id.is_number())
        && value["method"].is_string()
        && value.get("params").is_none_or(Value::is_object)
}

fn read_message(reader: &mut BufReader<UnixStream>) -> Result<Value, String> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_MESSAGE + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(display)?;
    if bytes.len() > MAX_MESSAGE || bytes.last() != Some(&b'\n') {
        return Err("INVALID_MESSAGE: отсутствует граница или превышен лимит".into());
    }
    pts_domain::strict_json(&bytes).map_err(display)
}

fn send_result(stream: &mut UnixStream, id: Value, result: Value) -> Result<(), String> {
    send_message(stream, &json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn send_error(stream: &mut UnixStream, id: Value, code: i32, message: &str) -> Result<(), String> {
    send_message(
        stream,
        &json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}

fn send_message(stream: &mut UnixStream, value: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(display)?;
    bytes.push(b'\n');
    stream.write_all(&bytes).map_err(display)
}

pub fn tracker_request(data_dir: &Path, method: &str, params: Value) -> Result<Value, ApiError> {
    let paths =
        Paths::new(data_dir, false).map_err(|e| ApiError::new(ErrorCode::StorageUnavailable, e))?;
    rpc_typed(&paths, method, params)
}
fn rpc(paths: &Paths, method: &str, params: Value) -> Result<Value, String> {
    rpc_typed(paths, method, params).map_err(display)
}
fn rpc_typed(paths: &Paths, method: &str, params: Value) -> Result<Value, ApiError> {
    let secret =
        token(paths, false).map_err(|e| ApiError::new(ErrorCode::StorageUnavailable, e))?;
    rpc_with_credential(paths, method, params, &secret, None)
}

enum RpcFailure {
    Transport(String),
    IncompatibleSession,
}

impl From<String> for RpcFailure {
    fn from(message: String) -> Self {
        Self::Transport(message)
    }
}

impl RpcFailure {
    fn into_api(self, profile: bool) -> ApiError {
        match self {
            Self::IncompatibleSession => ApiError::new(
                ErrorCode::IntegrationUnavailable,
                "Версия локальной службы или папка данных не совпадает с клиентом. Перезапустите приложение и подключение MCP, используя одну сборку и папку данных.",
            ),
            Self::Transport(message) if message == "ACCESS_DENIED" => access::denied(),
            Self::Transport(message) => ApiError::new(
                ErrorCode::StorageUnavailable,
                if profile {
                    "Локальная служба недоступна".into()
                } else {
                    message
                },
            ),
        }
    }
}

fn validate_session(opened: &Value, data: &Path) -> Result<(), RpcFailure> {
    if opened["api_version"] != API_VERSION
        || opened["service_version"] != SERVICE_VERSION
        || opened["data_dir"].as_str() != data.to_str()
    {
        return Err(RpcFailure::IncompatibleSession);
    }
    Ok(())
}

fn rpc_with_credential(
    paths: &Paths,
    method: &str,
    params: Value,
    secret: &str,
    profile_id: Option<&str>,
) -> Result<Value, ApiError> {
    (|| -> Result<Value, RpcFailure> {
        let mut stream =
            UnixStream::connect(&paths.socket).map_err(|e| format!("Служба недоступна: {e}"))?;
        if peer_uid(&stream)? != uid() {
            return Err(RpcFailure::Transport("ACCESS_DENIED".into()));
        }
        stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(display)?;
        stream
            .set_write_timeout(Some(IO_TIMEOUT))
            .map_err(display)?;
        let mut reader = BufReader::new(stream.try_clone().map_err(display)?);
        send_message(
            &mut stream,
            &json!({"jsonrpc":"2.0","id":1,"method":"session.open","params":{"credential":secret,"profile_id":profile_id}}),
        )?;
        let opened = response_result(read_message(&mut reader)?, 1)?;
        validate_session(&opened, &paths.data)?;
        send_message(
            &mut stream,
            &json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}),
        )?;
        read_message(&mut reader).map_err(Into::into)
    })()
    .map_err(|error| error.into_api(profile_id.is_some()))
    .and_then(|response| {
        if response["jsonrpc"] != "2.0" || response["id"] != 2 {
            return Err(ApiError::new(
                ErrorCode::IoError,
                "Некорректный ответ службы",
            ));
        }
        if let Some(data) = response.get("error").and_then(|e| e.get("data")) {
            return serde_json::from_value::<ApiError>(data.clone()).map_or_else(
                |_| {
                    Err(ApiError::new(
                        ErrorCode::IoError,
                        "Некорректная ошибка службы",
                    ))
                },
                Err,
            );
        }
        response_result(response, 2).map_err(|e| ApiError::new(ErrorCode::IoError, e))
    })
}

pub fn default_data_dir() -> Result<PathBuf, String> {
    if let Some(path) =
        std::env::var_os("PTS_DATA_DIR").or_else(|| std::env::var_os("LTT_DATA_DIR"))
    {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("PTS_DATA_DIR должен быть абсолютным".into());
        }
        return Ok(path);
    }
    let root = match std::env::var_os("XDG_DATA_HOME") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME не задан")?).join(".local/share"),
    };
    if !root.is_absolute() {
        return Err("Каталог данных должен быть абсолютным".into());
    }
    let current = root.join("pts-stage2");
    let legacy = root.join("ltt-stage2");
    Ok(if current.exists() || !legacy.exists() {
        current
    } else {
        legacy
    })
}
pub fn profile_request(
    data_dir: &Path,
    profile_id: &str,
    method: &str,
    params: Value,
) -> Result<Value, ApiError> {
    let paths = Paths::new(data_dir, false).map_err(|_| {
        ApiError::new(
            ErrorCode::StorageUnavailable,
            "Локальное хранилище недоступно",
        )
    })?;
    let credential = access::credential(&paths, profile_id)?;
    rpc_with_credential(&paths, method, params, &credential, Some(profile_id))
}
pub fn ensure_profile_service(
    executable: &Path,
    data_dir: &Path,
    profile_id: &str,
) -> Result<(), String> {
    let paths = Paths::new(data_dir, false)?;
    access::credential(&paths, profile_id).map_err(display)?;
    match UnixStream::connect(&paths.socket) {
        Ok(stream) => {
            drop(stream);
            profile_request(data_dir, profile_id, "projects.list", json!({})).map_err(display)?;
            return Ok(());
        }
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ECONNREFUSED)) => (),
        Err(e) => return Err(display(e)),
    }
    let p = access::profile(&paths, uuid::Uuid::parse_str(profile_id).map_err(display)?)
        .map_err(display)?;
    if !p.enabled {
        return Err("ACCESS_DENIED".into());
    }
    let log = safe_open(&paths.data.join("service.log"), true, true)?;
    let mut child = Command::new(executable)
        .arg("--pts-cli")
        .arg("service")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(display)?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if profile_request(data_dir, profile_id, "projects.list", json!({})).is_ok() {
            thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
        let _ = child.try_wait();
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Служба недоступна или профиль отключён".into())
}

fn response_result(value: Value, id: u64) -> Result<Value, String> {
    if value["jsonrpc"] != "2.0" || value["id"] != id {
        return Err("Некорректный ответ службы".into());
    }
    if let Some(error) = value.get("error") {
        return Err(error["message"].as_str().unwrap_or("Ошибка службы").into());
    }
    value
        .get("result")
        .cloned()
        .ok_or_else(|| "В ответе отсутствует result".into())
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_compatibility_errors_are_typed_and_private() {
        let data = Path::new("/private/local-data");
        let valid =
            json!({"api_version":API_VERSION,"service_version":SERVICE_VERSION,"data_dir":data});
        assert!(validate_session(&valid, data).is_ok());
        for field in ["api_version", "service_version", "data_dir"] {
            for value in [Value::Null, json!("private-incompatible-value")] {
                let mut opened = valid.clone();
                opened[field] = value;
                let error = validate_session(&opened, data)
                    .err()
                    .unwrap()
                    .into_api(true);
                assert!(matches!(error.code, ErrorCode::IntegrationUnavailable));
                assert!(!error.retryable);
                assert!(error.message.contains("Перезапустите"));
                assert!(!error.message.contains("private"));
            }
        }
    }

    #[test]
    fn transport_errors_keep_profile_privacy_and_auth_denial() {
        let error =
            RpcFailure::from("socket /private/token: permission denied".to_owned()).into_api(true);
        assert!(matches!(error.code, ErrorCode::StorageUnavailable));
        assert!(error.retryable);
        assert_eq!(error.message, "Локальная служба недоступна");
        let owner = RpcFailure::from("owner diagnostic".to_owned()).into_api(false);
        assert_eq!(owner.message, "owner diagnostic");
        let denied = RpcFailure::from("ACCESS_DENIED".to_owned()).into_api(true);
        assert!(matches!(denied.code, ErrorCode::AccessDenied));
        assert!(!denied.retryable);
    }

    fn private_tempdir() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        directory
    }

    #[test]
    fn atomic_probe_preserves_unicode_and_revision() {
        let dir = private_tempdir();
        let paths = Paths::new(dir.path(), true).unwrap();
        let first = write_record(&paths, "Проверка UTF-8\nстрока 2").unwrap();
        assert_eq!(first.probe.unwrap().revision, 1);
        let second = write_record(&paths, "Изменено").unwrap();
        assert_eq!(second.probe.unwrap().revision, 2);
        assert_eq!(read_probe(&paths).unwrap().unwrap().text, "Изменено");
        assert_eq!(fs::metadata(&paths.probe).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn corrupt_probe_is_not_overwritten() {
        let dir = private_tempdir();
        let paths = Paths::new(dir.path(), true).unwrap();
        atomic_write(&paths.probe, b"broken").unwrap();
        assert!(write_record(&paths, "new").is_err());
        assert_eq!(fs::read(&paths.probe).unwrap(), b"broken");
    }

    #[test]
    fn probe_symlinks_are_rejected() {
        let dir = private_tempdir();
        let paths = Paths::new(dir.path(), true).unwrap();
        let other = dir.path().join("other.json");
        fs::write(&other, "untouched").unwrap();
        std::os::unix::fs::symlink(&other, &paths.probe).unwrap();
        assert!(write_record(&paths, "new").is_err());
        assert_eq!(fs::read_to_string(other).unwrap(), "untouched");
    }
}
