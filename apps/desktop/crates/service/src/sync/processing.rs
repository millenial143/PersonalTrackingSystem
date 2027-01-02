//! Server-scoped, durable processing configuration. Prompt bodies are never logged.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
struct Envelope {
    etag: String,
    config: Value,
}
#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    request_id: Uuid,
    expected_etag: String,
    config: Value,
}
#[derive(Default, Serialize, Deserialize)]
struct Cache {
    current: Option<Envelope>,
    pending: Option<Pending>,
    conflict: Option<Envelope>,
}
fn path(root: &Path, settings: &Settings) -> Result<PathBuf> {
    Ok(root.join(format!(
        "sync-processing-{}.json",
        settings
            .server_id
            .ok_or_else(|| error("Сначала проверьте подключение к серверу"))?
    )))
}
fn load(root: &Path, settings: &Settings) -> Result<Cache> {
    let p = path(root, settings)?;
    if p.exists() {
        read_json(&p)
    } else {
        Ok(Cache::default())
    }
}
fn expose(cache: &Cache, settings: &Settings) -> Value {
    let config = cache
        .pending
        .as_ref()
        .map(|p| &p.config)
        .or_else(|| cache.current.as_ref().map(|e| &e.config));
    // Keep an old cache on disk, but never render obsolete JSON diary prompts
    // as if they were the current three-stage pipeline. Loading fetches v2.
    let config = config.filter(|c| c["schema_version"].as_u64() == Some(2));
    json!({"server_id":settings.server_id,"config":config,"etag":cache.current.as_ref().map(|e|&e.etag),"local_hash":local_hash(cache),"pending":cache.pending.is_some(),"conflict":cache.conflict})
}
fn local_hash(cache: &Cache) -> String {
    pts_storage::hash(
        serde_json::to_string(
            &cache
                .pending
                .as_ref()
                .map(|p| &p.config)
                .or_else(|| cache.current.as_ref().map(|e| &e.config)),
        )
        .unwrap()
        .as_bytes(),
    )
}
fn validate(config: &Value) -> Result<()> {
    let fail = || {
        error(
            "Проверьте типы и промпты обработки: до 32 KiB UTF-8 на промпт и 100 символов в названии",
        )
    };
    let keys = ["schema_version", "task_prompt", "diary_types"];
    if config
        .as_object()
        .is_none_or(|o| o.len() != keys.len() || o.keys().any(|k| !keys.contains(&k.as_str())))
    {
        return Err(fail());
    }
    if config["schema_version"].as_u64() != Some(2)
        || config["task_prompt"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty() || s.len() > 32768 || s.contains('\0'))
    {
        return Err(fail());
    }
    let types = config["diary_types"].as_array().ok_or_else(fail)?;
    if types.is_empty() || types.len() > 64 {
        return Err(fail());
    }
    let mut ids = std::collections::HashSet::new();
    for t in types {
        let required = [
            "id",
            "name",
            "enabled",
            "append_date",
            "correct_prompt",
            "themes_prompt",
            "title_prompt",
        ];
        if t.as_object().is_none_or(|o| {
            required.iter().any(|key| !o.contains_key(*key))
                || o.keys()
                    .any(|k| !required.contains(&k.as_str()) && k != "metadata_prompt")
        }) {
            return Err(fail());
        }
        let id = t["id"].as_str().ok_or_else(fail)?;
        if id.is_empty()
            || id.len() > 48
            || !id.as_bytes()[0].is_ascii_lowercase()
            || !id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
            || !ids.insert(id)
            || t["name"].as_str().is_none_or(|s| {
                s.trim().is_empty() || s.chars().count() > 100 || s.chars().any(|c| c.is_control())
            })
            || t["enabled"].as_bool().is_none()
            || t["append_date"].as_bool().is_none()
        {
            return Err(fail());
        }
        let fields = [
            "correct_prompt",
            "themes_prompt",
            "title_prompt",
            "metadata_prompt",
        ];
        for field in fields {
            if field == "metadata_prompt" && t.get(field).is_none() {
                continue;
            }
            if t[field].as_str().is_none_or(|s| {
                s.trim().is_empty() || s.len() > 32768 || s.contains('\0') || !s.contains("{text}")
            }) {
                return Err(fail());
            }
        }
    }
    Ok(())
}
pub(super) fn local(
    root: &Path,
    settings: &Settings,
    method: &str,
    params: &Value,
) -> Result<Value> {
    let mut cache = load(root, settings)?;
    if method == "processing.get" {
        return Ok(expose(&cache, settings));
    }
    if params["server_id"].as_str() != settings.server_id.map(|id| id.to_string()).as_deref() {
        return Err(conflict(
            "Изменилась привязка сервера. Черновик не отправлен",
        ));
    }
    if params["local_hash"].as_str() != Some(local_hash(&cache).as_str()) {
        return Err(conflict(
            "Настройки изменились. Загрузите актуальную версию",
        ));
    }
    if method == "processing.save" {
        if cache.conflict.is_some() {
            return Err(conflict("Сначала выберите локальную или серверную версию"));
        }
        let config = params["config"].clone();
        validate(&config)?;
        if let Some(old) = cache
            .pending
            .as_ref()
            .map(|p| &p.config)
            .or_else(|| cache.current.as_ref().map(|e| &e.config))
        {
            for t in old["diary_types"]
                .as_array()
                .ok_or_else(|| error("Повреждён кэш типов"))?
            {
                if !config["diary_types"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|n| n["id"] == t["id"])
                {
                    return Err(error("Сохраните тип и отключите его вместо удаления"));
                }
            }
        }
        cache.pending = Some(Pending {
            request_id: Uuid::new_v4(),
            expected_etag: cache
                .current
                .as_ref()
                .ok_or_else(|| error("Сначала получите настройки сервера"))?
                .etag
                .clone(),
            config,
        });
    } else if method == "processing.resolve" {
        let remote = cache
            .conflict
            .take()
            .ok_or_else(|| error("Нет конфликта настроек"))?;
        match params["choice"].as_str() {
            Some("server") => {
                cache.pending = None;
                cache.current = Some(remote);
            }
            Some("local") => {
                let mut config = cache
                    .pending
                    .as_ref()
                    .ok_or_else(|| error("Нет локальной версии"))?
                    .config
                    .clone();
                // Keep remote-only type definitions: recordings accepted while the
                // desktop was offline may already depend on those stable IDs.
                let missing = remote.config["diary_types"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| {
                        !config["diary_types"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|local| local["id"] == t["id"])
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                config["diary_types"]
                    .as_array_mut()
                    .unwrap()
                    .extend(missing);
                validate(&config)?;
                cache.pending = Some(Pending {
                    request_id: Uuid::new_v4(),
                    expected_etag: remote.etag.clone(),
                    config,
                });
                cache.current = Some(remote);
            }
            _ => return Err(error("Выберите локальную или серверную версию")),
        }
    } else {
        return Err(error("Неизвестная операция настроек"));
    }
    write_json(&path(root, settings)?, &cache)?;
    Ok(expose(&cache, settings))
}
pub(super) fn synchronize(root: &Path, settings: &Settings, remote: &Remote) -> Result<Value> {
    let mut cache = load(root, settings)?;
    let old_pending = cache
        .pending
        .as_ref()
        .is_some_and(|p| p.config["schema_version"].as_u64() == Some(1));
    let old_current = cache
        .current
        .as_ref()
        .is_some_and(|p| p.config["schema_version"].as_u64() == Some(1));
    if old_pending || old_current {
        let backup = path(root, settings)?.with_extension("v1-backup.json");
        if !backup.exists() {
            write_json(&backup, &cache)?;
        }
    }
    if old_pending {
        let envelope: Envelope =
            serde_json::from_value(remote.request(Method::GET, "/v1/processing/config", None)?)
                .map_err(|_| error("Некорректные настройки сервера"))?;
        validate(&envelope.config)
            .map_err(|_| error("Обновите сервер для настройки обработки дневника"))?;
        let pending = cache.pending.as_mut().unwrap();
        migrate_draft(&mut pending.config, &envelope.config)?;
        pending.request_id = Uuid::new_v4();
        // The user explicitly chooses between the migrated offline draft and
        // the actual server version. Task prompt and custom type fields survive.
        cache.conflict = Some(envelope);
        write_json(&path(root, settings)?, &cache)?;
        return Ok(expose(&cache, settings));
    }
    if let Some(pending) = cache.pending.clone() {
        if cache.conflict.is_none() {
            let payload = serde_json::to_value(&pending).unwrap();
            match remote.request(Method::PUT, "/v1/processing/config", Some(&payload)) {
                Ok(value) => {
                    let envelope: Envelope = serde_json::from_value(value)
                        .map_err(|_| error("Некорректный ответ настроек обработки"))?;
                    validate(&envelope.config)?;
                    if envelope.config != pending.config {
                        return Err(error("Сервер подтвердил другую версию настроек"));
                    }
                    cache.current = Some(envelope);
                    cache.pending = None;
                    write_json(&path(root, settings)?, &cache)?;
                }
                Err(e) if matches!(e.code, ErrorCode::Conflict) => {
                    let envelope: Envelope =
                        serde_json::from_value(e.current.unwrap_or(Value::Null))
                            .map_err(|_| error("Не удалось получить конфликт настроек"))?;
                    validate(&envelope.config)?;
                    cache.conflict = Some(envelope);
                    write_json(&path(root, settings)?, &cache)?;
                    return Ok(expose(&cache, settings));
                }
                Err(_) => {
                    return Err(error(
                        "Настройки сохранены локально; сервер недоступен или отклонил запрос",
                    ));
                }
            }
        }
    }
    let envelope: Envelope = serde_json::from_value(
        remote
            .request(Method::GET, "/v1/processing/config", None)
            .map_err(|_| error("Не удалось получить настройки обработки"))?,
    )
    .map_err(|_| error("Некорректные настройки сервера"))?;
    validate(&envelope.config)?;
    if cache.pending.is_some() {
        cache.conflict = Some(envelope);
    } else {
        cache.current = Some(envelope);
    }
    write_json(&path(root, settings)?, &cache)?;
    Ok(expose(&cache, settings))
}

fn migrate_draft(config: &mut Value, server: &Value) -> Result<()> {
    let defaults = server["diary_types"]
        .as_array()
        .and_then(|types| types.first())
        .ok_or_else(|| error("На сервере нет типов дневника"))?;
    config["schema_version"] = json!(2);
    for kind in config["diary_types"]
        .as_array_mut()
        .ok_or_else(|| error("Повреждён кэш типов"))?
    {
        let source = server["diary_types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|remote| remote["id"] == kind["id"])
            .unwrap_or(defaults);
        let fields = kind
            .as_object_mut()
            .ok_or_else(|| error("Повреждён кэш типа"))?;
        fields.remove("metadata_prompt");
        for field in [
            "correct_prompt",
            "themes_prompt",
            "title_prompt",
            "metadata_prompt",
        ] {
            if let Some(value) = source.get(field) {
                fields.insert(field.into(), value.clone());
            }
        }
    }
    validate(config)
}
#[cfg(test)]
#[path = "../../../../../../tests/rust/service/unit/sync_processing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../../../../../tests/rust/service/unit/sync_processing_http_tests.rs"]
mod http_tests;
