//! Owner-managed MCP profiles. Credentials never enter owner API responses.
use super::*;
use pts_domain::*;
use uuid::Uuid;
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    profiles: Vec<AccessProfile>,
    pending: Option<Pending>,
    #[serde(default)]
    database_bindings: std::collections::BTreeMap<Uuid, String>,
    // Historical catalog IDs distinguish newly connected projects from projects
    // the owner explicitly excluded. Kept private and scoped by profile binding.
    #[serde(default)]
    auto_add_seen_projects: std::collections::BTreeMap<Uuid, std::collections::BTreeSet<Uuid>>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    id: Uuid,
    receipt: Receipt,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    method: String,
    params: Value,
    result: ProfileView,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Audit {
    last_used_at: Option<String>,
    last_error: Option<String>,
}
fn err(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::StorageUnavailable, e.to_string())
}
pub(super) fn denied() -> ApiError {
    ApiError::new(
        ErrorCode::AccessDenied,
        "Нет доступа к операции или проекту",
    )
}
fn private_json<T: serde::de::DeserializeOwned>(path: &Path) -> pts_domain::Result<T> {
    let mut bytes = vec![];
    safe_open(path, false, false)
        .map_err(err)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(err("Превышен размер настроек доступа"));
    }
    decode(strict_json(&bytes)?)
}
fn write_json<T: Serialize>(path: &Path, value: &T) -> pts_domain::Result<()> {
    let b = serde_json::to_vec_pretty(value).map_err(err)?;
    if b.len() > 4 * 1024 * 1024 {
        return Err(err("Превышен размер настроек доступа"));
    }
    atomic_write(path, &b).map_err(err)
}
fn load(paths: &Paths) -> pts_domain::Result<Profiles> {
    let p = paths.data.join("profiles.json");
    match fs::symlink_metadata(&p) {
        Ok(_) => private_json(&p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Profiles::default()),
        Err(e) => Err(err(e)),
    }
}
pub(super) fn database_context(paths: &Paths) -> pts_domain::Result<String> {
    pts_storage::Store::new(&paths.data)?.request("database.get", json!({}))?["context"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| err("База не вернула идентификатор контекста"))
}
// Old installations have no binding map. Bind them before any database switch,
// not on their first request against an unrelated newly selected database.
pub(super) fn prepare_database_bindings(paths: &Paths) -> pts_domain::Result<()> {
    prepare_bindings(paths, false)
}
pub(super) fn prepare_database_switch(paths: &Paths) -> pts_domain::Result<()> {
    prepare_bindings(paths, true)
}
fn prepare_bindings(paths: &Paths, recovery: bool) -> pts_domain::Result<()> {
    let mut state = load(paths)?;
    if state
        .profiles
        .iter()
        .all(|p| state.database_bindings.contains_key(&p.id))
    {
        return Ok(());
    }
    let context = match database_context(paths) {
        Ok(context) => context,
        Err(_) if recovery => format!(
            "unavailable:{}",
            pts_storage::hash(paths.data.to_string_lossy().as_bytes())
        ),
        Err(error) => return Err(error),
    };
    for profile in &state.profiles {
        state
            .database_bindings
            .entry(profile.id)
            .or_insert_with(|| context.clone());
    }
    write_json(&paths.data.join("profiles.json"), &state)
}
fn binding_matches(paths: &Paths, state: &Profiles, id: Uuid) -> pts_domain::Result<bool> {
    Ok(state.database_bindings.get(&id) == Some(&database_context(paths)?))
}
fn connected_projects(paths: &Paths) -> pts_domain::Result<std::collections::BTreeSet<Uuid>> {
    let catalog: ProjectsList =
        decode(pts_storage::Store::new(&paths.data)?.request("projects.list", json!({}))?)?;
    Ok(catalog.projects.into_iter().map(|p| p.project_id).collect())
}
// Reconcile before returning owner settings or authorizing MCP requests. A crash
// after connecting a project cannot permanently miss its automatic grant, and
// discovery/import use the same catalog without exposing an owner operation to MCP.
fn reconcile_projects(paths: &Paths) -> pts_domain::Result<Profiles> {
    let mut state = load(paths)?;
    if !state
        .profiles
        .iter()
        .any(|p| p.enabled && p.auto_add_projects)
    {
        return Ok(state);
    }
    let context = database_context(paths)?;
    let catalog = connected_projects(paths)?;
    let mut changed = false;
    for p in &mut state.profiles {
        if !p.enabled
            || !p.auto_add_projects
            || state.database_bindings.get(&p.id) != Some(&context)
        {
            continue;
        }
        let Some(seen) = state.auto_add_seen_projects.get_mut(&p.id) else {
            // Conservative recovery for a profile without a catalog snapshot:
            // existing projects never become implicitly authorized.
            state.auto_add_seen_projects.insert(p.id, catalog.clone());
            changed = true;
            continue;
        };
        let additions: Vec<_> = catalog.difference(seen).copied().collect();
        if additions.is_empty() {
            continue;
        }
        seen.extend(additions.iter().copied());
        p.project_ids.extend(additions);
        p.project_ids.sort();
        p.project_ids.dedup();
        p.revision = p
            .revision
            .checked_add(1)
            .ok_or_else(|| err("Исчерпан revision"))?;
        p.updated_at = now();
        changed = true;
    }
    if changed {
        write_json(&paths.data.join("profiles.json"), &state)?;
    }
    Ok(state)
}
fn credential_path(paths: &Paths, id: Uuid) -> PathBuf {
    paths
        .data
        .join("profile-credentials")
        .join(format!("{id}.token"))
}
pub(super) fn credential(paths: &Paths, id: &str) -> pts_domain::Result<String> {
    let id = Uuid::parse_str(id).map_err(|_| denied())?;
    private_dir(&paths.data.join("profile-credentials")).map_err(err)?;
    let mut value = String::new();
    safe_open(&credential_path(paths, id), false, false)
        .map_err(|_| denied())?
        .take(65)
        .read_to_string(&mut value)
        .map_err(|_| denied())?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(denied());
    }
    Ok(value)
}
pub(super) fn profile(paths: &Paths, id: Uuid) -> pts_domain::Result<AccessProfile> {
    load(paths)?
        .profiles
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(denied)
}
pub(super) fn authenticate(
    paths: &Paths,
    id: &str,
    secret: &str,
) -> pts_domain::Result<AccessProfile> {
    let id = Uuid::parse_str(id).map_err(|_| denied())?;
    if credential(paths, &id.to_string())? != secret {
        return Err(denied());
    }
    let p = profile(paths, id)?;
    if !p.enabled {
        return Err(denied());
    }
    Ok(p)
}
fn view(paths: &Paths, p: AccessProfile) -> pts_domain::Result<ProfileView> {
    let path = paths
        .data
        .join("profile-audit")
        .join(format!("{}.json", p.id));
    let audit = if path.exists() {
        private_json::<Audit>(&path)?
    } else {
        Audit::default()
    };
    Ok(ProfileView {
        etag: pts_storage::hash(&serde_json::to_vec(&p).unwrap()),
        profile: p,
        last_used_at: audit.last_used_at,
        last_error: audit.last_error,
    })
}
pub(super) fn audit(paths: &Paths, id: Uuid, error: Option<&ApiError>) {
    let result = (|| -> pts_domain::Result<()> {
        let dir = paths.data.join("profile-audit");
        private_dir(&dir).map_err(err)?;
        let code = error.map(|e| {
            serde_json::to_value(&e.code)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        });
        write_json(
            &dir.join(format!("{id}.json")),
            &Audit {
                last_used_at: Some(now()),
                last_error: code,
            },
        )
    })();
    if result.is_err() {
        eprintln!("profile audit unavailable");
    }
}
fn validate_settings(paths: &Paths, name: &str, ids: &mut Vec<Uuid>) -> pts_domain::Result<()> {
    if name.trim().is_empty() || name.chars().count() > 100 {
        return Err(ApiError::field("name", "Название профиля: 1..100 символов"));
    }
    ids.sort();
    ids.dedup();
    let known = pts_storage::Store::new(&paths.data)?.request("projects.list", json!({}))?;
    for id in ids {
        if !known["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["project_id"] == id.to_string())
        {
            return Err(ApiError::field("project_ids", "Проект не подключён"));
        }
    }
    Ok(())
}
pub(super) fn owner_request(
    paths: &Paths,
    method: &str,
    params: Value,
) -> pts_domain::Result<Value> {
    prepare_database_bindings(paths)?;
    let params = match method {
        "access.create" => {
            let mut p: AccessCreate = decode(params)?;
            p.name = p.name.trim().into();
            p.project_ids.sort();
            p.project_ids.dedup();
            json!(p)
        }
        "access.update" => {
            let mut p: AccessUpdate = decode(params)?;
            p.name = p.name.trim().into();
            p.project_ids.sort();
            p.project_ids.dedup();
            json!(p)
        }
        "access.revoke" => json!(decode::<AccessRevoke>(params)?),
        _ => params,
    };
    let mut state = reconcile_projects(paths)?;
    if method == "access.list" {
        let _: Empty = decode(params)?;
        let context = database_context(paths)?;
        return Ok(json!(AccessList {
            profiles: state
                .profiles
                .into_iter()
                .filter(|p| state.database_bindings.get(&p.id) == Some(&context))
                .map(|p| view(paths, p))
                .collect::<pts_domain::Result<_>>()?
        }));
    }
    let request_id = params
        .get("request_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| ApiError::field("request_id", "Нужен request_id UUID"))?;
    let receipts = paths.data.join("access-receipts");
    private_dir(&receipts).map_err(err)?;
    let receipt_path = receipts.join(format!("{request_id}.json"));
    if let Some(pending) = &state.pending {
        if pending.id == request_id {
            if !binding_matches(paths, &state, pending.receipt.result.profile.id)? {
                return Err(denied());
            }
            return replay(&pending.receipt, method, &params);
        }
        // A previous config commit remains retryable even if its receipt could
        // not be finalized. Persist it before replacing this single pending slot.
        write_json(
            &receipts.join(format!("{}.json", pending.id)),
            &pending.receipt,
        )?;
    }
    if fs::symlink_metadata(&receipt_path).is_ok() {
        let receipt = private_json::<Receipt>(&receipt_path)?;
        if !binding_matches(paths, &state, receipt.result.profile.id)? {
            return Err(denied());
        }
        return replay(&receipt, method, &params);
    }

    let mut p = match method {
        "access.create" => {
            let mut input: AccessCreate = decode(params.clone())?;
            if state.profiles.iter().any(|p| p.id == input.request_id) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "Профиль уже существует; используйте другой request_id",
                ));
            }
            validate_settings(paths, &input.name, &mut input.project_ids)?;
            if state.profiles.len() >= 100 {
                return Err(ApiError::field("profiles", "Максимум 100 профилей"));
            }
            let dir = paths.data.join("profile-credentials");
            private_dir(&dir).map_err(err)?;
            let token_path = credential_path(paths, input.request_id);
            if !token_path.exists() {
                atomic_write(&token_path, random_hex().map_err(err)?.as_bytes()).map_err(err)?;
            }
            credential(paths, &input.request_id.to_string())?;
            AccessProfile {
                id: input.request_id,
                name: input.name.trim().into(),
                project_ids: input.project_ids,
                auto_add_projects: input.auto_add_projects,
                write: input.write,
                project_context: input.project_context,
                enabled: true,
                created_at: now(),
                updated_at: now(),
                revision: 1,
            }
        }
        "access.update" => {
            let mut input: AccessUpdate = decode(params.clone())?;
            if !binding_matches(paths, &state, input.profile_id)? {
                return Err(denied());
            }
            validate_settings(paths, &input.name, &mut input.project_ids)?;
            let mut p = state
                .profiles
                .iter()
                .find(|p| p.id == input.profile_id)
                .cloned()
                .ok_or_else(denied)?;
            check_etag(paths, &p, &input.expected_etag)?;
            p.name = input.name.trim().into();
            p.project_ids = input.project_ids;
            p.auto_add_projects = input.auto_add_projects;
            p.write = input.write;
            p.project_context = input.project_context;
            p.enabled = input.enabled;
            p.revision = p
                .revision
                .checked_add(1)
                .ok_or_else(|| err("Исчерпан revision"))?;
            p.updated_at = now();
            p
        }
        "access.revoke" => {
            let input: AccessRevoke = decode(params.clone())?;
            if !binding_matches(paths, &state, input.profile_id)? {
                return Err(denied());
            }
            let mut p = state
                .profiles
                .iter()
                .find(|p| p.id == input.profile_id)
                .cloned()
                .ok_or_else(denied)?;
            check_etag(paths, &p, &input.expected_etag)?;
            p.enabled = false;
            p.revision = p
                .revision
                .checked_add(1)
                .ok_or_else(|| err("Исчерпан revision"))?;
            p.updated_at = now();
            p
        }
        _ => return Err(denied()),
    };
    p.project_ids.sort();
    state
        .database_bindings
        .insert(p.id, database_context(paths)?);
    // Every explicit settings write acknowledges the current catalog. In
    // particular, enabling/re-enabling must not grant projects added while off.
    state
        .auto_add_seen_projects
        .entry(p.id)
        .or_default()
        .extend(connected_projects(paths)?);
    let result = view(paths, p.clone())?;
    state.profiles.retain(|old| old.id != p.id);
    state.profiles.push(p);
    if serde_json::to_vec(&state.profiles).unwrap().len() > 600_000 && result.profile.enabled {
        return Err(ApiError::field(
            "profiles",
            "Превышен объём настроек профилей",
        ));
    }
    state.pending = Some(Pending {
        id: request_id,
        receipt: Receipt {
            method: method.into(),
            params,
            result: result.clone(),
        },
    });
    write_json(&paths.data.join("profiles.json"), &state)?;
    if write_json(&receipt_path, &state.pending.as_ref().unwrap().receipt).is_err() {
        eprintln!("profile receipt completion pending; settings committed");
    }
    Ok(json!(result))
}
fn replay(receipt: &Receipt, method: &str, params: &Value) -> pts_domain::Result<Value> {
    let mut recorded = receipt.params.clone();
    if matches!(receipt.method.as_str(), "access.create" | "access.update")
        && let Some(recorded) = recorded.as_object_mut()
    {
        recorded.entry("auto_add_projects").or_insert(json!(false));
    }
    if receipt.method != method || recorded != *params {
        return Err(ApiError::new(
            ErrorCode::IdempotencyMismatch,
            "request_id уже использован с другими данными",
        ));
    }
    Ok(json!(receipt.result))
}
fn check_etag(paths: &Paths, p: &AccessProfile, etag: &str) -> pts_domain::Result<()> {
    let current = view(paths, p.clone())?;
    if current.etag != etag {
        let mut e = ApiError::new(ErrorCode::Conflict, "Настройки профиля изменены");
        e.current = Some(json!(current));
        return Err(e);
    }
    Ok(())
}
// Every request is authorized from persisted current settings, before any replay lookup.
pub(super) fn authorize(
    paths: &Paths,
    id: Uuid,
    method: &str,
    params: &mut Value,
) -> pts_domain::Result<AccessProfile> {
    prepare_database_bindings(paths)?;
    let state = reconcile_projects(paths)?;
    if !binding_matches(paths, &state, id)? {
        return Err(denied());
    }
    let p = state
        .profiles
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(denied)?;
    if !p.enabled {
        return Err(denied());
    }
    let writes = matches!(
        method,
        "tasks.create"
            | "tasks.update"
            | "tasks.reorder"
            | "tasks.delete"
            | "tasks.restore"
            | "tasks.copy"
    );
    if !(writes
        || matches!(
            method,
            "projects.list" | "projects.get" | "tasks.list" | "tasks.get" | "dashboard.get"
        ))
        || writes && !p.write
    {
        return Err(denied());
    }
    let allowed = |v: &Value| {
        v.as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .is_some_and(|id| p.project_ids.contains(&id))
    };
    for key in ["project_id", "target_project_id"] {
        if let Some(value) = params.get(key)
            && !value.is_null()
            && !allowed(value)
        {
            return Err(denied());
        }
    }
    if let Some(ids) = params.get("project_ids")
        && (!ids.is_array() || ids.as_array().unwrap().iter().any(|id| !allowed(id)))
    {
        return Err(denied());
    }
    if method == "dashboard.get"
        && let Some(filters) = params.get("filters").filter(|v| !v.is_null())
    {
        if let Some(id) = filters.get("project_id").filter(|v| !v.is_null())
            && !allowed(id)
        {
            return Err(denied());
        }
        if let Some(ids) = filters.get("project_ids")
            && (!ids.is_array() || ids.as_array().unwrap().iter().any(|id| !allowed(id)))
        {
            return Err(denied());
        }
    }
    if method == "tasks.list" || method == "dashboard.get" {
        let explicit = params.get("project_id").is_some_and(|v| !v.is_null())
            || params
                .get("project_ids")
                .and_then(Value::as_array)
                .is_some_and(|v| !v.is_empty());
        if !explicit {
            params["project_ids"] = json!(p.project_ids);
        }
        if p.project_ids.is_empty() {
            return Err(denied());
        }
    }
    if !p.project_context
        && (params
            .get("file_links")
            .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
            || params
                .get("patch")
                .and_then(|v| v.get("file_links"))
                .is_some())
    {
        return Err(denied());
    }
    Ok(p)
}
pub(super) fn redact(value: &mut Value, p: &AccessProfile) {
    if let Some(projects) = value.get_mut("projects").and_then(Value::as_array_mut) {
        projects.retain(|v| {
            v.get("project_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .is_some_and(|id| p.project_ids.contains(&id))
        });
    }
    if value.get("personal_project_id").is_some_and(|v| {
        !v.is_null()
            && !v
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .is_some_and(|id| p.project_ids.contains(&id))
    }) {
        value["personal_project_id"] = Value::Null;
    }
    if !p.project_context {
        strip_paths(value);
    }
}
fn strip_paths(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if object.contains_key("canonical_path") {
                object.insert("canonical_path".into(), Value::String(String::new()));
            }
            if object.contains_key("file_links") {
                object.insert("file_links".into(), json!([]));
            }
            if let Some(items) = object.get_mut("diagnostics").and_then(Value::as_array_mut) {
                for item in items {
                    if let Some(diagnostic) = item.as_object_mut() {
                        diagnostic.insert("path".into(), json!(""));
                        diagnostic.insert("message".into(), json!("Не удалось прочитать часть данных проекта; подробности в приложении"));
                    }
                }
            }
            // Traverse only response envelopes. Task extensions and calendar
            // payloads are arbitrary user data, not protocol-shaped objects.
            for key in [
                "projects", "project", "tasks", "task", "sections", "current",
            ] {
                if let Some(child) = object.get_mut(key) {
                    strip_paths(child);
                }
            }
        }
        Value::Array(array) => {
            for child in array {
                strip_paths(child);
            }
        }
        _ => {}
    }
}
pub(super) fn redact_error(error: &mut ApiError, p: Option<&AccessProfile>) {
    if let Some(p) = p {
        if p.project_context {
            return;
        }
        if let Some(current) = &mut error.current {
            redact(current, p);
        }
    } else {
        error.current = None;
    }
    if matches!(
        error.code,
        ErrorCode::IoError
            | ErrorCode::StorageUnavailable
            | ErrorCode::ProjectUnavailable
            | ErrorCode::ReadOnly
    ) {
        error.message = "Операция недоступна; проверьте состояние проекта в приложении".into();
        error.field_errors.clear();
    }
}

#[cfg(test)]
#[path = "../../../../../tests/rust/service/unit/access_tests.rs"]
mod tests;
