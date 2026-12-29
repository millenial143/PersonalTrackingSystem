//! Desktop-owned sync coordinator; never runs inside the serial local RPC loop.
mod assets;
pub(crate) mod automatic;
mod diary;
mod maintenance;
mod processing;
mod reprocess;
use super::{atomic_write, safe_open};
use pts_domain::{ApiError, ErrorCode, Result};
use pts_storage::sync::{self as storage, Snapshot};
use reqwest::{Method, Url, blocking::Client};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Settings {
    origin: String,
    token: String,
    ca_pem: String,
    server_id: Option<Uuid>,
    diary_folder: String,
    allow_loopback_http: bool,
    automatic_paused: bool,
}
pub(super) fn error(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::IntegrationUnavailable, message)
}
fn ambiguous_response(message: impl Into<String>) -> ApiError {
    let mut error = error(message);
    // The request may already have committed. Callers must replay their durable
    // receipt instead of replacing its request_id or dropping pending state.
    error.retryable = true;
    error
}
pub(super) fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
pub(super) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    safe_open(path, false, false)
        .map_err(error)?
        .take(storage::LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| error("Не удалось прочитать состояние синхронизации"))?;
    if bytes.len() > storage::LIMIT {
        return Err(error("Состояние синхронизации превышает лимит"));
    }
    serde_json::from_slice(&bytes).map_err(|_| error("Повреждено состояние синхронизации"))
}
pub(super) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|_| error("Не удалось сохранить состояние"))?;
    if bytes.len() > storage::LIMIT {
        return Err(error("Состояние синхронизации превышает 64 MiB"));
    }
    atomic_write(path, &bytes).map_err(error)
}
fn load(root: &Path) -> Result<Settings> {
    let path = root.join("sync-settings.json");
    if !path.exists() {
        return Ok(Settings::default());
    }
    read_json(&path)
}
fn exposed(settings: &Settings) -> Value {
    json!({"origin":settings.origin,"has_token":!settings.token.is_empty(),"ca_pem":settings.ca_pem,"server_id":settings.server_id,"diary_folder":settings.diary_folder,"allow_loopback_http":settings.allow_loopback_http})
}
fn validate(settings: &mut Settings) -> Result<()> {
    let mut url = Url::parse(settings.origin.trim())
        .map_err(|_| error("Укажите URL сервера, например https://server.example:443"))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(error("Адрес должен содержать только протокол, хост и порт"));
    }
    let loopback = matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    );
    if url.scheme() != "https"
        && !(url.scheme() == "http" && settings.allow_loopback_http && loopback)
    {
        return Err(error(
            "Требуется HTTPS; тестовый HTTP разрешён только для loopback",
        ));
    }
    if settings.token.is_empty()
        || settings.token.len() > 4096
        || settings.token.chars().any(|c| c.is_control())
    {
        return Err(error("Укажите ключ устройства"));
    }
    if settings.ca_pem.len() > 65536 {
        return Err(error("Сертификат превышает 64 KiB"));
    }
    if !settings.ca_pem.trim().is_empty() {
        reqwest::Certificate::from_pem(settings.ca_pem.as_bytes())
            .map_err(|_| error("Неверный PEM сертификат CA"))?;
    }
    url.set_path("");
    settings.origin = url.as_str().trim_end_matches('/').to_owned();
    if !settings.diary_folder.is_empty() {
        let folder = Path::new(&settings.diary_folder);
        let meta = fs::symlink_metadata(folder).map_err(|_| error("Папка дневника недоступна"))?;
        if !folder.is_absolute() || !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(error("Выберите обычную абсолютную папку дневника"));
        }
        settings.diary_folder = folder
            .canonicalize()
            .map_err(|_| error("Папка дневника недоступна"))?
            .to_string_lossy()
            .into();
    }
    Ok(())
}
pub(super) struct Remote {
    client: Client,
    settings: Settings,
}
impl Remote {
    fn new(settings: Settings) -> Result<Self> {
        Self::with_timeout(settings, Duration::from_secs(60))
    }

    fn with_timeout(mut settings: Settings, timeout: Duration) -> Result<Self> {
        validate(&mut settings)?;
        let mut builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout);
        if !settings.ca_pem.trim().is_empty() {
            builder = builder.add_root_certificate(
                reqwest::Certificate::from_pem(settings.ca_pem.as_bytes())
                    .map_err(|_| error("Неверный CA"))?,
            );
        }
        Ok(Self {
            client: builder
                .build()
                .map_err(|_| error("Не удалось настроить TLS"))?,
            settings,
        })
    }
    pub(super) fn request(
        &self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
    ) -> Result<Value> {
        let recurrence_sync = method == Method::POST && path == "/v1/sync";
        let task_exchange = recurrence_sync
            || method == Method::GET
                && (path == "/v1/snapshot" || path.starts_with("/v1/snapshot?"));
        let mut request = self
            .client
            .request(method, format!("{}{}", self.settings.origin, path))
            .bearer_auth(&self.settings.token);
        if recurrence_sync {
            request = request.header("x-pts-recurrence-fence", "1");
        }
        if task_exchange {
            request = request
                .header("x-pts-task-move", "1")
                .header("x-pts-instruction-modules", "1");
        }
        if let Some(value) = payload {
            if serde_json::to_vec(value).unwrap().len() > storage::LIMIT {
                return Err(error("Запрос превышает 64 MiB"));
            }
            request = request.json(value);
        }
        let response=request.send().map_err(|_|ambiguous_response("Сервер недоступен или TLS-сертификат не прошёл проверку. Данные сохранены; повторите синхронизацию"))?;
        let status = response.status();
        let mut bytes = vec![];
        response
            .take(storage::LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                ambiguous_response("Ответ сервера не получен полностью; повторите запрос")
            })?;
        if bytes.len() > storage::LIMIT {
            return Err(ambiguous_response("Ответ сервера превышает 64 MiB"));
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| ambiguous_response("Сервер вернул некорректный JSON"))?;
        if !status.is_success() {
            let mut e = ApiError::new(
                if status.as_u16() == 409 {
                    ErrorCode::Conflict
                } else if matches!(status.as_u16(), 401 | 403) {
                    ErrorCode::AccessDenied
                } else {
                    ErrorCode::IntegrationUnavailable
                },
                value["error"]["message"]
                    .as_str()
                    .unwrap_or("Запрос отклонён сервером"),
            );
            e.retryable = value["error"]["retryable"].as_bool().unwrap_or(false);
            e.current = value.get("current").cloned();
            return Err(e);
        }
        Ok(value)
    }
    fn snapshot(&self) -> Result<Snapshot> {
        self.task_snapshot("/v1/snapshot")
    }
    fn task_snapshot(&self, path: &str) -> Result<Snapshot> {
        let snapshot: Snapshot = serde_json::from_value(self.request(Method::GET, path, None)?)
            .map_err(|_| error("Некорректный снимок сервера"))?;
        storage::validate_snapshot(&snapshot)?;
        if self
            .settings
            .server_id
            .is_some_and(|id| id != snapshot.server_id)
        {
            return Err(conflict(
                "Изменился ID сервера. Старые данные не отправлены",
            ));
        }
        Ok(snapshot)
    }

    fn snapshot_with_moves(
        &self,
        root: &Path,
        expected: &str,
        snapshot: Snapshot,
    ) -> Result<Snapshot> {
        if snapshot.move_seq == 0 {
            return Ok(snapshot);
        }
        let Some(cursor) = storage::cursor_for_fetch(root, expected, snapshot.server_id)? else {
            return Ok(snapshot);
        };
        if snapshot.move_seq <= cursor {
            return Ok(snapshot);
        }
        let with_moves = self.task_snapshot(&format!("/v1/snapshot?after_move_seq={cursor}"))?;
        if with_moves.server_id != snapshot.server_id || with_moves.move_seq < snapshot.move_seq {
            return Err(conflict("Версия сервера изменилась во время синхронизации"));
        }
        Ok(with_moves)
    }

    fn sync_database(&self, root: &Path, expected: &str, mut snapshot: Snapshot) -> Result<Value> {
        let mut received = 0;
        for pass in 0..16 {
            snapshot = self.snapshot_with_moves(root, expected, snapshot)?;
            let pending = storage::prepare(root, expected, &snapshot)?;
            let mut result: Snapshot = serde_json::from_value(self.request(
                Method::POST,
                "/v1/sync",
                Some(&pending.request),
            )?)
            .map_err(|_| error("Некорректный ответ синхронизации"))?;
            if result.server_id != snapshot.server_id {
                return Err(conflict("Изменился ID сервера"));
            }
            if !snapshot.supports_moves()
                && !snapshot.supports_instruction_modules()
                && (result.revision < snapshot.revision
                    || result.revision == snapshot.revision
                        && snapshot.supports_recurrence()
                        && !result.supports_recurrence())
            {
                result.revision = snapshot.revision;
                result.records = snapshot.records.clone();
                result.capabilities = snapshot.capabilities.clone();
                result.recurrence_issues = snapshot.recurrence_issues.clone();
            }
            let mut outcome = storage::finish(root, expected, &pending, &result)?;
            if pending.request["move_v1"]["kind"] == "seed"
                && result.move_result["status"] == "conflict"
            {
                return Err(conflict(
                    "Начальное заполнение не принято сервером. Локальные перемещения сохранены",
                ));
            }
            received += outcome["received"].as_u64().unwrap_or_default();
            outcome["received"] = json!(received);
            let more = outcome["more_modules"] == true
                || (snapshot.supports_moves() || snapshot.supports_instruction_modules())
                    && (outcome["more_moves"] == true
                        || result.revision < snapshot.revision
                        || matches!(
                            result.move_result["status"].as_str(),
                            Some("applied" | "stale")
                        ));
            if !more {
                return Ok(outcome);
            }
            if pass == 15 {
                let mut pending = conflict(
                    "Подтверждённые переносы сохранены. Для остальных изменений повторите синхронизацию",
                );
                pending.retryable = true;
                return Err(pending);
            }
            snapshot = self.snapshot()?;
        }
        unreachable!()
    }
}

fn check_context(root: &Path, expected: &str) -> Result<()> {
    if pts_storage::database_info(root)?["context"].as_str() != Some(expected) {
        return Err(conflict("Открыта другая база. Обновите настройки"));
    }
    Ok(())
}

/// Called only by the owner desktop command. Never added to MCP allowlists.
pub fn request(root: &Path, expected: &str, method: &str, params: Value) -> Result<Value> {
    check_context(root, expected)?;
    if method == "automatic" {
        return automatic::run(root, expected);
    }
    let lock = safe_open(&root.join("sync-operation.lock"), true, false).map_err(error)?;
    lock.try_lock()
        .map_err(|_| ApiError::new(ErrorCode::Busy, "Синхронизация уже выполняется"))?;
    let mut settings = load(root)?;
    match method {
        "get" => Ok(exposed(&settings)),
        "reset_binding" => {
            if params["confirm"].as_bool() != Some(true) {
                return Err(ApiError::field(
                    "confirm",
                    "Подтвердите отключение прежнего сервера",
                ));
            }
            let expected_server = params["expected_server_id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(|| {
                    ApiError::field("expected_server_id", "Укажите ID прежнего сервера")
                })?;
            if settings.server_id.is_some_and(|id| id != expected_server) {
                return Err(conflict("Привязка сервера изменилась. Обновите настройки"));
            }
            check_context(root, expected)?;
            // Only forget the identity. Per-server history and all local data remain intact.
            if settings.server_id.is_some() {
                settings.server_id = None;
                settings.automatic_paused = true;
                write_json(&root.join("sync-settings.json"), &settings)?;
            }
            Ok(exposed(&settings))
        }
        "save" => {
            let origin = params["origin"]
                .as_str()
                .ok_or_else(|| error("Укажите адрес"))?
                .to_owned();
            let address_changed =
                settings.origin.trim_end_matches('/') != origin.trim_end_matches('/');
            settings.origin = origin;
            settings.ca_pem = params["ca_pem"].as_str().unwrap_or("").into();
            settings.diary_folder = params["diary_folder"].as_str().unwrap_or("").into();
            settings.allow_loopback_http = params["allow_loopback_http"].as_bool().unwrap_or(false);
            if let Some(token) = params["token"].as_str().filter(|v| !v.is_empty()) {
                settings.token = token.into();
            }
            validate(&mut settings)?;
            if address_changed && settings.server_id.is_some() {
                Remote::new(settings.clone())?.snapshot()?;
            }
            settings.automatic_paused = false;
            write_json(&root.join("sync-settings.json"), &settings)?;
            Ok(exposed(&settings))
        }
        "server.backup" | "diary.import.types" | "diary.import" => {
            maintenance::run(root, expected, settings, method, &params)
        }
        "processing.get" | "processing.save" | "processing.resolve" => {
            processing::local(root, &settings, method, &params)
        }
        "diary.reprocess_status" | "diary.reprocess_retry" => {
            reprocess::read_or_retry(&settings, method == "diary.reprocess_retry", &params)
        }
        "test" | "database" | "restore" | "diary" | "diary.resolve" | "assets.resolve"
        | "processing.sync" | "diary.reprocess" => {
            if method == "diary.reprocess"
                && params["server_id"].as_str()
                    != settings.server_id.map(|id| id.to_string()).as_deref()
            {
                return Err(conflict(
                    "Изменилась привязка сервера. Повторная обработка не отправлена",
                ));
            }
            if let Some(server) = params.get("automatic_server_id") {
                if settings.automatic_paused
                    || settings
                        .server_id
                        .map(|id| json!(id))
                        .unwrap_or(Value::Null)
                        != *server
                {
                    return Err(conflict(
                        "Привязка изменена; автоматическая синхронизация остановлена",
                    ));
                }
            }
            let remote = Remote::new(settings.clone())?;
            let snapshot = remote.snapshot()?;
            if settings.server_id.is_none() || settings.automatic_paused {
                settings.server_id = Some(snapshot.server_id);
                settings.automatic_paused = false;
                write_json(&root.join("sync-settings.json"), &settings)?;
            }
            check_context(root, expected)?;
            match method {
                "test" => Ok(
                    json!({"server_id":snapshot.server_id,"database_id":snapshot.database_id,"records":snapshot.records.len()}),
                ),
                "database" => remote.sync_database(root, expected, snapshot),
                "restore" => {
                    let path = params["path"]
                        .as_str()
                        .ok_or_else(|| error("Выберите новый файл базы"))?;
                    storage::restore_file(root, expected, Path::new(path), &snapshot)?;
                    Ok(json!({"path":path,"database_id":snapshot.database_id}))
                }
                "processing.sync" => processing::synchronize(root, &settings, &remote),
                "diary.reprocess" => reprocess::run(root, &settings, &remote, &params),
                "assets.resolve" => assets::resolve(root, &settings, &remote, &params),
                "diary" => {
                    let info = remote.request(Method::GET, "/v1/info", None)?;
                    if info["capabilities"]["processing_config"].as_bool() == Some(true) {
                        let state = processing::synchronize(root, &settings, &remote)?;
                        if !state["conflict"].is_null() {
                            return Err(conflict("Разрешите конфликт настроек обработки"));
                        }
                    }
                    if info["capabilities"]["diary_assets"].as_bool() == Some(true) {
                        assets::run(root, &settings, &remote, &params)
                    } else {
                        diary::run(root, &settings, &remote, &params)
                    }
                }
                _ => diary::resolve(root, &settings, &remote, &params),
            }
        }
        "conflicts.summary" => {
            let Some(id) = settings.server_id else {
                return Ok(json!({"pending":false}));
            };
            let pending = storage::has_conflicts(root, expected, id)?
                || diary::has_conflicts(root, &settings)?
                || assets::has_conflicts(root, &settings)?;
            Ok(json!({"pending":pending}))
        }
        "conflicts.archive" => {
            let before = params["before"]
                .as_str()
                .map(str::parse::<i64>)
                .transpose()
                .map_err(|_| error("Некорректная позиция в архиве"))?;
            storage::conflict_archive_page(root, expected, before)
        }
        "conflicts" => {
            let mut rows = if let Some(id) = settings.server_id {
                storage::conflicts(root, expected, id)?
            } else {
                vec![]
            };
            for row in &mut rows {
                row["local_hash"] = json!(storage::conflict_hash(row));
            }
            let mut files = diary::conflicts(root, &settings)?;
            files.extend(assets::conflicts(root, &settings)?);
            for file in &mut files {
                file["conflict_version"] = json!(pts_storage::hash(
                    &serde_json::to_vec(file).map_err(|cause| error(cause.to_string()))?
                ));
            }
            if params["paged"] == true {
                let mut page = storage::conflict_archive_page(root, expected, None)?;
                page["records"] = json!(rows);
                page["files"] = json!(files);
                return Ok(page);
            }
            let archive = storage::conflict_archive(root, expected)?;
            Ok(json!({"records":rows,"files":files,"archive":archive}))
        }
        "resolve" => {
            let server = settings
                .server_id
                .ok_or_else(|| error("Сервер не подключён"))?;
            let remote = Remote::new(settings.clone())?;
            let snapshot = remote.snapshot_with_moves(root, expected, remote.snapshot()?)?;
            if storage::refresh_conflict(
                root,
                expected,
                &snapshot,
                params["kind"].as_str().unwrap_or(""),
                params["id"].as_str().unwrap_or(""),
            )? {
                return Err(conflict(
                    "Серверная версия изменилась. Повторите синхронизацию и сравните актуальные варианты",
                ));
            }
            storage::resolve_with_confirmation(
                root,
                expected,
                server,
                params["kind"].as_str().unwrap_or(""),
                params["id"].as_str().unwrap_or(""),
                params["local_hash"].as_str().unwrap_or(""),
                params["choice"].as_str().unwrap_or(""),
                params["confirm"] == true,
            )?;
            Ok(json!({"resolved":true}))
        }
        _ => Err(ApiError::new(
            ErrorCode::AccessDenied,
            "Неизвестная операция синхронизации",
        )),
    }
}

#[cfg(test)]
mod reset_binding_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn settings_enforce_tls_and_never_expose_tokens() {
        let mut settings = Settings {
            origin: "http://example.org:8080".into(),
            token: "private-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        assert!(validate(&mut settings).is_err());
        settings.origin = "https://user:password@example.org".into();
        assert!(validate(&mut settings).is_err());
        settings.origin = "https://example.org/path".into();
        assert!(validate(&mut settings).is_err());
        settings.origin = "https://example.org:443".into();
        validate(&mut settings).unwrap();
        assert!(
            !serde_json::to_string(&exposed(&settings))
                .unwrap()
                .contains("private-key")
        );
        settings.origin = "http://127.0.0.1:8080".into();
        validate(&mut settings).unwrap();
        settings.allow_loopback_http = false;
        assert!(validate(&mut settings).is_err());
    }
    #[test]
    fn private_settings_keep_key_on_blank_update_and_reject_stale_database() {
        let dir = tempfile::tempdir().unwrap();
        let store = pts_storage::Store::new(dir.path()).unwrap();
        let info = store.request("database.get", json!({})).unwrap();
        let context = info["context"].as_str().unwrap();
        let params = json!({"origin":"https://example.org","token":"private-key","ca_pem":"","diary_folder":""});
        let result = request(dir.path(), context, "save", params).unwrap();
        assert_eq!(result["has_token"], true);
        assert!(result.get("token").is_none());
        request(
            dir.path(),
            context,
            "save",
            json!({"origin":"https://example.org","token":""}),
        )
        .unwrap();
        assert_eq!(load(dir.path()).unwrap().token, "private-key");
        assert_eq!(
            fs::metadata(dir.path().join("sync-settings.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
        assert!(request(dir.path(), "stale", "get", json!({})).is_err());
    }
}
