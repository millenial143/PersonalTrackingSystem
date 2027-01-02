//! A durable repeat request owns its receipt until the server confirms it.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    recording_id: Uuid,
    request_id: Uuid,
}

fn path(root: &Path, settings: &Settings) -> Result<PathBuf> {
    Ok(root.join(format!(
        "sync-diary-reprocess-{}.json",
        settings
            .server_id
            .ok_or_else(|| error("Сначала проверьте подключение к серверу"))?
    )))
}

fn parse_id(params: &Value, key: &str) -> Result<Uuid> {
    params[key]
        .as_str()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| error("Укажите UUID записи из имени TXT-файла"))
}

pub(super) fn read_or_retry(settings: &Settings, retry: bool, params: &Value) -> Result<Value> {
    let server_id = parse_id(params, "server_id")?;
    let recording_id = parse_id(params, "recording_id")?;
    if settings.server_id != Some(server_id) {
        return Err(conflict("Привязка сервера изменилась. Обновите настройки"));
    }
    let remote = Remote::new(settings.clone())?;
    let info = remote.request(Method::GET, "/v1/info", None)?;
    if info["server_id"] != json!(server_id) {
        return Err(conflict("Привязка сервера изменилась. Обновите настройки"));
    }
    let route = format!("/v1/recordings/{recording_id}");
    let result = remote.request(Method::GET, &route, None)?;
    let row = diary_status(&result, recording_id)?;
    if retry {
        let request_id = parse_id(params, "request_id")?;
        let result = remote.request(
            Method::POST,
            &format!("{route}/retry"),
            Some(&json!({"request_id":request_id})),
        )?;
        return diary_status(&result, recording_id);
    }
    Ok(row)
}

fn diary_status(result: &Value, recording_id: Uuid) -> Result<Value> {
    let row = &result["recording"];
    if row["id"] != json!(recording_id) || row["kind"] != "diary" {
        return Err(error("Сервер не подтвердил дневниковую запись с этим UUID"));
    }
    Ok(json!({"recording":{"id":row["id"], "state":row["state"], "error":row["error"]}}))
}

fn synced(result: &Value) -> Result<()> {
    if result["conflicts"].as_u64() != Some(0)
        || result["deletions"]
            .as_array()
            .is_none_or(|items| !items.is_empty())
    {
        return Err(conflict(
            "Сначала синхронизируйте дневник: разрешите конфликты и подтвердите удаление файлов. Повторная обработка не отправлена",
        ));
    }
    Ok(())
}

pub(super) fn run(
    root: &Path,
    settings: &Settings,
    remote: &Remote,
    params: &Value,
) -> Result<Value> {
    let recording_id = parse_id(params, "recording_id")?;
    let request_id = parse_id(params, "request_id")?;
    let pending_path = path(root, settings)?;
    let pending = if pending_path.exists() {
        let pending: Pending = read_json(&pending_path)?;
        if pending.recording_id != recording_id {
            return Err(conflict(format!(
                "Сначала повторите отправку записи {}: ответ на предыдущий запрос ещё не получен",
                pending.recording_id
            )));
        }
        // A lost ACK can have already published the new page. Do not upload a
        // stale local note before replaying the original server receipt.
        pending
    } else {
        if settings.diary_folder.is_empty() {
            return Err(error("Сначала выберите и сохраните папку дневника"));
        }
        let info = remote.request(Method::GET, "/v1/info", None)?;
        if info["capabilities"]["diary_assets"].as_bool() != Some(true)
            || info["capabilities"]["diary_reprocess"].as_bool() != Some(true)
        {
            return Err(error(
                "Обновите сервер: повторная обработка требует синхронизации файлов дневника",
            ));
        }
        if info["capabilities"]["processing_config"].as_bool() == Some(true) {
            let state = processing::synchronize(root, settings, remote)?;
            if !state["conflict"].is_null() {
                return Err(conflict("Разрешите конфликт настроек обработки"));
            }
        }
        synced(&assets::run(
            root,
            settings,
            remote,
            &json!({"confirm_deletions":[]}),
        )?)?;
        let pending = Pending {
            recording_id,
            request_id,
        };
        write_json(&pending_path, &pending)?;
        pending
    };
    let response = remote.request(
        Method::POST,
        &format!("/v1/recordings/{}/reprocess", pending.recording_id),
        Some(&json!({"request_id":pending.request_id})),
    );
    match response {
        Ok(value) => {
            if value["recording"]["id"].as_str() != Some(pending.recording_id.to_string().as_str())
            {
                return Err(error(
                    "Сервер подтвердил другую запись. Повторите отправку с тем же UUID",
                ));
            }
            fs::remove_file(pending_path).map_err(|_| {
                error("Ответ получен, но не удалось завершить локальный запрос. Повторите отправку")
            })?;
            Ok(value)
        }
        Err(e) => {
            // Explicit rejection means no operation was accepted. Transport
            // failures must keep the original ID, even across app restarts.
            if !e.retryable {
                fs::remove_file(pending_path)
                    .map_err(|_| error("Не удалось сохранить отказ сервера"))?;
            }
            Err(e)
        }
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/rust/service/unit/sync_reprocess_tests.rs"]
mod tests;
