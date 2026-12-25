//! Background scheduling lives in the daemon, so MCP writes also trigger sync.
use super::*;
use std::{sync::mpsc, thread, time::Instant};

const PERIOD: Duration = Duration::from_secs(30);
const DEBOUNCE: Duration = Duration::from_secs(2);

enum Signal {
    Changed(Instant),
    Stop,
}

pub(crate) struct Scheduler(mpsc::Sender<Signal>);
impl Scheduler {
    pub(crate) fn start(root: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut deadline = Deadline::new(Instant::now());
            loop {
                let now = Instant::now();
                if deadline.due(now) {
                    // This thread performs network I/O; the local RPC writer never waits.
                    if let Ok(info) = pts_storage::database_info(&root)
                        && let Some(context) = info["context"].as_str()
                        && let Err(error) = run(&root, context)
                    {
                        eprintln!(
                            "{}",
                            json!({"event":"automatic_sync_failed","code":error.code,"message":error.message})
                        );
                    }
                    deadline.finished(Instant::now());
                }
                match receiver.recv_timeout(deadline.wait(Instant::now())) {
                    Ok(Signal::Changed(at)) => deadline.changed(at),
                    Ok(Signal::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                }
            }
        });
        Self(sender)
    }
    pub(crate) fn changed(&self, method: &str) {
        if changes_database(method) {
            let _ = self.0.send(Signal::Changed(Instant::now()));
        }
    }
}
impl Drop for Scheduler {
    fn drop(&mut self) {
        let _ = self.0.send(Signal::Stop);
    }
}

fn changes_database(method: &str) -> bool {
    matches!(
        method,
        "tasks.create"
            | "tasks.update"
            | "tasks.delete"
            | "tasks.restore"
            | "tasks.copy"
            | "tasks.move"
            | "tasks.reorder"
            | "projects.connect"
            | "database.open"
            | "database.create"
    )
}

struct Deadline {
    periodic: Instant,
    changed: Option<Instant>,
}
impl Deadline {
    fn new(now: Instant) -> Self {
        Self {
            periodic: now,
            changed: None,
        }
    }
    fn changed(&mut self, at: Instant) {
        self.changed = Some(self.changed.map_or(at, |old| old.max(at)));
    }
    fn next(&self) -> Instant {
        self.changed
            .map_or(self.periodic, |at| self.periodic.min(at + DEBOUNCE))
    }
    fn due(&self, now: Instant) -> bool {
        now >= self.next()
    }
    fn wait(&self, now: Instant) -> Duration {
        self.next().saturating_duration_since(now)
    }
    fn finished(&mut self, now: Instant) {
        self.periodic = now + PERIOD;
        self.changed = None;
    }
}

/// A final exchange must be acknowledged, not merely queued, before closing.
/// Existing pending requests remain durable if any operation fails.
pub(super) fn run(root: &Path, expected: &str) -> Result<Value> {
    check_context(root, expected)?;
    let settings = load(root)?;
    if settings.automatic_paused {
        return Ok(json!({"skipped":true,"reason":"binding_reset"}));
    }
    if settings.origin.is_empty() || settings.token.is_empty() {
        return Ok(json!({"skipped":true,"reason":"not_configured"}));
    }
    let database = request(
        root,
        expected,
        "database",
        json!({"automatic_server_id":settings.server_id}),
    )?;
    // Even without a selected diary folder, refresh/send processing configuration.
    let settings = load(root)?;
    if settings.automatic_paused {
        return Ok(json!({"skipped":true,"reason":"binding_reset"}));
    }
    let bound_server = settings
        .server_id
        .ok_or_else(|| error("Сервер не подключён"))?;
    let remote = Remote::new(settings.clone())?;
    let info = remote.request(Method::GET, "/v1/info", None)?;
    let processing = if info["capabilities"]["processing_config"].as_bool() == Some(true) {
        let state = request(
            root,
            expected,
            "processing.sync",
            json!({"automatic_server_id":bound_server}),
        )?;
        if !state["conflict"].is_null() {
            return Err(conflict("Разрешите конфликт настроек обработки"));
        }
        Some(state)
    } else {
        None
    };
    let diary = if !settings.diary_folder.is_empty() {
        Some(request(
            root,
            expected,
            "diary",
            json!({"automatic_server_id":bound_server}),
        )?)
    } else {
        None
    };
    let conflicts = database["conflicts"].as_u64().unwrap_or(0)
        + diary
            .as_ref()
            .and_then(|v| v["conflicts"].as_u64())
            .unwrap_or(0);
    let deletions = diary
        .as_ref()
        .and_then(|v| v["deletions"].as_array())
        .map_or(0, Vec::len);
    if conflicts > 0 || deletions > 0 {
        return Err(conflict(
            "Нужно разрешить конфликты или подтвердить удаления в настройках синхронизации. Локальные данные сохранены",
        ));
    }
    Ok(json!({"skipped":false,"database":database,"diary":diary,"processing":processing}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_periodic_and_trailing_debounce_are_bounded() {
        let start = Instant::now();
        let mut d = Deadline::new(start);
        assert!(d.due(start));
        d.finished(start);
        assert!(!d.due(start + Duration::from_secs(29)));
        assert!(d.due(start + Duration::from_secs(30)));
        d.changed(start + Duration::from_secs(1));
        d.changed(start + Duration::from_secs(2));
        assert!(!d.due(start + Duration::from_secs(3)));
        assert!(d.due(start + Duration::from_secs(4)));
        // Old queued signals cannot replace a later mutation time.
        d.changed(start);
        assert_eq!(
            d.wait(start + Duration::from_secs(3)),
            Duration::from_secs(1)
        );
        d.changed(start + Duration::from_secs(29));
        assert!(d.due(start + PERIOD));
    }
    #[test]
    fn all_task_mutations_including_mcp_notify_but_reads_do_not() {
        for method in [
            "tasks.create",
            "tasks.update",
            "tasks.delete",
            "tasks.restore",
            "tasks.copy",
            "tasks.reorder",
            "projects.connect",
            "database.open",
            "database.create",
        ] {
            assert!(changes_database(method), "{method}");
        }
        for method in [
            "tasks.get",
            "tasks.list",
            "dashboard.get",
            "projects.list",
            "instructions.get",
            "access.update",
        ] {
            assert!(!changes_database(method), "{method}");
        }
    }
    #[test]
    fn unconfigured_automatic_sync_is_an_offline_noop_and_context_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let info = pts_storage::Store::new(dir.path())
            .unwrap()
            .request("database.get", json!({}))
            .unwrap();
        let context = info["context"].as_str().unwrap();
        assert_eq!(
            request(dir.path(), context, "automatic", json!({})).unwrap()["skipped"],
            true
        );
        assert!(request(dir.path(), "stale", "automatic", json!({})).is_err());
        assert!(!dir.path().join("sync-settings.json").exists());
    }
}
