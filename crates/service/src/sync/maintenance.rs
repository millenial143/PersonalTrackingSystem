use super::*;

pub(super) fn run(
    root: &Path,
    expected: &str,
    settings: Settings,
    method: &str,
    params: &Value,
) -> Result<Value> {
    let server = settings
        .server_id
        .filter(|_| !settings.automatic_paused)
        .ok_or_else(|| error("Сначала проверьте подключение к серверу"))?;
    if params["server_id"].as_str() != Some(server.to_string().as_str()) {
        return Err(conflict("Привязка сервера изменилась. Обновите настройки"));
    }
    let backup = method == "server.backup";
    let remote = if backup || method == "diary.import" {
        Remote::with_timeout(settings, Duration::from_secs(1800))?
    } else {
        Remote::new(settings)?
    };
    let info = remote.request(Method::GET, "/v1/info", None)?;
    if info["server_id"].as_str() != Some(server.to_string().as_str()) {
        return Err(conflict("Изменился ID сервера"));
    }
    check_context(root, expected)?;
    if backup {
        if info["capabilities"]["server_backup"].as_bool() != Some(true) {
            return Err(error("Обновите сервер для сохранения резервной копии"));
        }
        let path = params["path"]
            .as_str()
            .map(Path::new)
            .ok_or_else(|| error("Выберите файл для резервной копии"))?;
        return download_backup(&remote, path);
    }
    if info["capabilities"]["diary_transcript_import"].as_bool() != Some(true) {
        return Err(error("Обновите сервер для импорта расшифровок"));
    }
    let pending_path = root.join(format!("sync-diary-import-{server}.json"));
    if method == "diary.import.types" {
        let mut menu = remote.request(Method::GET, "/v1/diary/types", None)?;
        if pending_path.exists() {
            let pending: PendingImport = read_json(&pending_path)?;
            menu["pending_diary_type"] = json!(pending.diary_type);
        }
        return Ok(menu);
    }
    import_transcripts(root, &pending_path, &remote, &info, params)
}

fn download_backup(remote: &Remote, path: &Path) -> Result<Value> {
    let parent = path
        .parent()
        .filter(|_| path.is_absolute() && path.file_name().is_some())
        .ok_or_else(|| error("Выберите абсолютный путь к новому файлу архива"))?;
    if path.symlink_metadata().is_ok() {
        return Err(error("Файл уже существует. Выберите другое имя"));
    }
    let response = remote
        .client
        .get(format!("{}/v1/backup", remote.settings.origin))
        .bearer_auth(&remote.settings.token)
        .send()
        .map_err(|_| error("Не удалось получить резервную копию. Проверьте соединение и TLS"))?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(error(format!(
            "Сервер не выдал резервную копию (HTTP {})",
            response.status().as_u16()
        )));
    }
    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE);
    if !content_type.is_some_and(|value| value == "application/x-tar") {
        return Err(error("Сервер вернул ответ другого формата вместо архива"));
    }
    let length = response
        .content_length()
        .filter(|length| *length > 0)
        .ok_or_else(|| error("Сервер не указал размер резервной копии"))?;
    save_archive(parent, path, length, response)
}

fn save_archive(parent: &Path, path: &Path, length: u64, body: impl Read) -> Result<Value> {
    let mut temp = tempfile::Builder::new()
        .prefix(".pts-backup-")
        .tempfile_in(parent)
        .map_err(|_| error("Не удалось создать временный файл для резервной копии"))?;
    let mut body =
        std::io::BufReader::with_capacity(1024 * 1024, body.take(length.saturating_add(1)));
    let bytes = std::io::copy(&mut body, temp.as_file_mut()).map_err(|_| {
        error("Не удалось скачать архив полностью. Проверьте соединение и свободное место")
    })?;
    if bytes != length {
        return Err(error("Получен неполный архив резервной копии"));
    }
    temp.as_file()
        .sync_all()
        .map_err(|_| error("Не удалось записать архив на диск"))?;
    temp.persist_noclobber(path)
        .map_err(|_| error("Не удалось сохранить архив. Проверьте путь и выберите новое имя"))?;
    Ok(json!({"bytes": bytes}))
}

#[derive(Deserialize, Serialize)]
struct PendingImport {
    diary_type: String,
    request_id: Uuid,
}

fn import_transcripts(
    root: &Path,
    path: &Path,
    remote: &Remote,
    info: &Value,
    params: &Value,
) -> Result<Value> {
    let diary_type = params["diary_type"]
        .as_str()
        .ok_or_else(|| error("Выберите тип записей"))?;
    let pending = if path.exists() {
        let pending: PendingImport = read_json(path)?;
        if pending.diary_type != diary_type {
            return Err(conflict(format!(
                "Ответ на предыдущую отправку не получен. Повторите её с типом {}",
                pending.diary_type
            )));
        }
        pending
    } else {
        let settings = &remote.settings;
        if settings.diary_folder.is_empty() {
            return Err(error("Сначала выберите и сохраните папку дневника"));
        }
        if info["capabilities"]["processing_config"].as_bool() == Some(true) {
            let state = processing::synchronize(root, settings, remote)?;
            if !state["conflict"].is_null() {
                return Err(conflict("Разрешите конфликт настроек обработки"));
            }
        }
        let result = assets::run(root, settings, remote, &json!({"confirm_deletions": []}))?;
        if result["conflicts"].as_u64() != Some(0)
            || result["deletions"]
                .as_array()
                .is_none_or(|rows| !rows.is_empty())
        {
            return Err(conflict(
                "Разрешите конфликты дневника и проверьте удаления файлов перед импортом",
            ));
        }
        let pending = PendingImport {
            diary_type: diary_type.into(),
            request_id: Uuid::new_v4(),
        };
        write_json(path, &pending)?;
        pending
    };
    let result = remote.request(
        Method::POST,
        "/v1/diary/import-transcripts",
        Some(&json!(pending)),
    );
    match result {
        Ok(value) if value["queued"].is_u64() && value["skipped"].is_u64() => {
            fs::remove_file(path)
                .map_err(|_| error("Не удалось завершить импорт на ПК. Повторите запрос"))?;
            Ok(value)
        }
        Ok(_) => Err(ambiguous_response(
            "Сервер не подтвердил результат импорта. Повторите запрос",
        )),
        Err(cause) => {
            if !cause.retryable {
                fs::remove_file(path)
                    .map_err(|_| error("Не удалось очистить состояние импорта"))?;
            }
            Err(cause)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn backup_publishes_private_file_only_after_complete_download() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("backup.tar");
        let archive = b"synthetic archive";
        let length = archive.len() as u64;
        let result = save_archive(folder.path(), &path, length, archive.as_slice()).unwrap();
        assert_eq!(result["bytes"], length);
        assert_eq!(fs::read(&path).unwrap(), archive);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert!(save_archive(folder.path(), &path, 4, b"edit".as_slice()).is_err());
        assert_eq!(fs::read(&path).unwrap(), archive);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn partial_download_leaves_no_archive() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("backup.tar");
        assert!(save_archive(folder.path(), &path, 100, b"partial".as_slice()).is_err());
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
