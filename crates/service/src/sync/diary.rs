use super::*;
use std::{
    collections::{BTreeMap, HashSet},
    ffi::CString,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

const MAX_TEXT: usize = 4 * 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
struct Meta {
    id: Uuid,
    recording_id: Uuid,
    kind: String,
    name: String,
    revision: u64,
    sha256: String,
    deleted: bool,
    updated_at: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Document {
    file: Meta,
    text: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    remote: Meta,
    local_name: String,
    local_hash: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Attempt {
    body: Value,
    local_name: String,
    local_hash: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct FileConflict {
    id: Uuid,
    name: String,
    local_text: Option<String>,
    local_hash: Option<String>,
    current: Document,
    copy_name: String,
}
#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    entries: BTreeMap<Uuid, Entry>,
    pending: BTreeMap<Uuid, Attempt>,
    conflicts: BTreeMap<Uuid, FileConflict>,
}

fn manifest_path(root: &Path, settings: &Settings) -> Result<PathBuf> {
    let id = settings
        .server_id
        .ok_or_else(|| error("Сервер не подключён"))?;
    Ok(root.join(format!(
        "sync-diary-{}.json",
        pts_storage::hash(format!("{id}:{}", settings.diary_folder).as_bytes())
    )))
}
fn load(root: &Path, settings: &Settings) -> Result<Manifest> {
    let p = manifest_path(root, settings)?;
    if p.exists() {
        read_json(&p)
    } else {
        Ok(Manifest::default())
    }
}
fn save(root: &Path, settings: &Settings, m: &Manifest) -> Result<()> {
    write_json(&manifest_path(root, settings)?, m)
}
fn folder(settings: &Settings) -> Result<PathBuf> {
    if settings.diary_folder.is_empty() {
        return Err(error("Выберите папку дневника"));
    }
    let p = PathBuf::from(&settings.diary_folder);
    let meta = fs::symlink_metadata(&p)
        .map_err(|_| error("Папка дневника недоступна; удаления не отправлены"))?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || p.canonicalize().map_err(|_| error("Папка недоступна"))? != p
    {
        return Err(error("Папка дневника изменена или является симлинком"));
    }
    Ok(p)
}
fn valid_name(name: &str) -> Result<()> {
    if name.len() > 180
        || !name.ends_with(".md")
        || name.contains(['/', '\\'])
        || name.chars().any(|c| c.is_control())
        || (name.starts_with(".pts-") || name.starts_with(".ltt-"))
    {
        return Err(error("Некорректное имя Markdown-файла"));
    }
    Ok(())
}
fn read_file(path: &Path) -> Result<String> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| error("Не удалось прочитать файл дневника; удаления не отправлены"))?;
    let meta = f
        .metadata()
        .map_err(|_| error("Не удалось прочитать файл"))?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > MAX_TEXT as u64 {
        return Err(error("Файл дневника небезопасен или превышает 4 MiB"));
    }
    let mut s = String::new();
    f.take(MAX_TEXT as u64 + 1)
        .read_to_string(&mut s)
        .map_err(|_| error("Файл дневника должен быть UTF-8"))?;
    if s.len() > MAX_TEXT {
        return Err(error("Файл превышает 4 MiB"));
    }
    Ok(s)
}
fn id_from_text(text: &str) -> Option<Uuid> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return None;
    }
    let mut id = None;
    for line in lines.take(100) {
        if line == "---" {
            return id;
        }
        if let Some(value) = line
            .strip_prefix("pts_file_id:")
            .or_else(|| line.strip_prefix("ltt_file_id:"))
        {
            if id.is_some() {
                return None;
            }
            id = Some(Uuid::parse_str(value.trim().trim_matches(['\'', '"'])).ok()?);
        }
    }
    None
}
fn with_identity(id: Uuid, text: &str) -> Result<String> {
    if let Some(actual) = id_from_text(text) {
        if actual != id {
            return Err(error("ID дневника не совпадает с файлом"));
        }
        return Ok(text.into());
    }
    Ok(format!("---\npts_file_id: {id}\n---\n\n{text}"))
}
fn sync_directory(dir: &Path) -> Result<()> {
    File::open(dir)
        .and_then(|file| file.sync_all())
        .map_err(|_| error("Не удалось сохранить папку дневника"))
}
fn digest(text: &str) -> String {
    pts_storage::hash(text.as_bytes())
}
fn scan(dir: &Path, known: &HashSet<Uuid>) -> Result<BTreeMap<Uuid, (String, String)>> {
    let mut result = BTreeMap::new();
    let mut count = 0;
    for entry in fs::read_dir(dir).map_err(|_| error("Папка дневника недоступна"))?
    {
        let entry = entry.map_err(|_| error("Не удалось прочитать папку"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".md") || (name.starts_with(".pts-") || name.starts_with(".ltt-")) {
            continue;
        }
        count += 1;
        if count > 50_000 {
            return Err(error("Слишком много Markdown-файлов"));
        }
        let meta = entry
            .file_type()
            .map_err(|_| error("Не удалось проверить файл"))?;
        if meta.is_symlink() {
            return Err(error(
                "В папке дневника есть Markdown-симлинк; синхронизация остановлена",
            ));
        }
        if !meta.is_file() {
            continue;
        }
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(entry.path())
            .map_err(|_| error("Файл недоступен"))?;
        let mut header = vec![];
        f.take(4096)
            .read_to_end(&mut header)
            .map_err(|_| error("Файл недоступен"))?;
        let Some(id) = id_from_text(&String::from_utf8_lossy(&header)) else {
            continue;
        };
        if !known.contains(&id) {
            continue;
        }
        valid_name(&name)?;
        let text = read_file(&entry.path())?;
        if result.insert(id, (name, text)).is_some() {
            return Err(conflict(
                "Один ID дневника встречается в нескольких файлах. Уберите дубликат",
            ));
        }
    }
    Ok(result)
}
/// Safe replacement preserves the actual exchanged inode before discarding it.
fn publish(dir: &Path, name: &str, text: &str, expected: Option<&str>) -> Result<()> {
    valid_name(name)?;
    if text.len() > MAX_TEXT {
        return Err(error("Файл превышает 4 MiB"));
    }
    let target = dir.join(name);
    let temp = dir.join(format!(".pts-write-{}", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .map_err(|_| error("Не удалось создать файл дневника"))?;
    file.write_all(text.as_bytes())
        .map_err(|_| error("Не удалось записать дневник"))?;
    file.sync_all()
        .map_err(|_| error("Не удалось сохранить дневник"))?;
    drop(file);
    let result = (|| {
        if let Some(hash) = expected {
            if digest(&read_file(&target)?) != hash {
                return Err(conflict("Файл изменился во время синхронизации"));
            }
            let backup = dir.join(format!(".pts-previous-{}.md", Uuid::new_v4()));
            let a = CString::new(temp.as_os_str().as_encoded_bytes())
                .map_err(|_| error("Некорректный путь"))?;
            let b = CString::new(target.as_os_str().as_encoded_bytes())
                .map_err(|_| error("Некорректный путь"))?;
            let status = unsafe {
                libc::renameat2(
                    libc::AT_FDCWD,
                    a.as_ptr(),
                    libc::AT_FDCWD,
                    b.as_ptr(),
                    libc::RENAME_EXCHANGE,
                )
            };
            if status == 0 {
                // The exact previous inode is retained even if an external editor
                // replaced it between our CAS check and the exchange.
                fs::rename(&temp,&backup).map_err(|_|error("Предыдущая версия осталась в .pts-write; не удалось переместить её в архив"))?;
                if digest(&read_file(&backup)?) != hash {
                    return Err(conflict(
                        "Параллельная правка сохранена в .pts-previous-файле; проверьте обе версии",
                    ));
                }
            } else {
                // FUSE may not support exchange. Move the actual old inode aside
                // first; publish with create-new semantics so another writer wins
                // rather than being overwritten in the small publication window.
                fs::rename(&target, &backup)
                    .map_err(|_| error("Не удалось сохранить предыдущую версию"))?;
                if digest(&read_file(&backup)?) != hash {
                    if fs::hard_link(&backup, &target).is_ok() {
                        let _ = fs::remove_file(&backup);
                    }
                    return Err(conflict(
                        "Файл изменился во время синхронизации; предыдущая версия сохранена",
                    ));
                }
                if fs::hard_link(&temp, &target).is_err() {
                    if fs::hard_link(&backup, &target).is_ok() {
                        let _ = fs::remove_file(&backup);
                    }
                    return Err(conflict(
                        "Файл появился во время синхронизации; обе версии сохранены",
                    ));
                }
                fs::remove_file(&temp).map_err(|_| error("Не удалось завершить замену"))?;
            }
        } else {
            fs::hard_link(&temp, &target)
                .map_err(|_| conflict("Имя дневника занято другим файлом"))?;
            fs::remove_file(&temp).map_err(|_| error("Не удалось завершить создание файла"))?;
        }
        File::open(dir)
            .map_err(|_| error("Папка недоступна"))?
            .sync_all()
            .map_err(|_| error("Не удалось сохранить папку"))
    })();
    // Never delete a temporary path after exchange: it could contain the user's
    // previous inode if archiving failed. The hidden file is safe to retain.
    let synced = File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(|_| error("Не удалось сохранить папку дневника"));
    result.and(synced)
}

fn absent_name(dir: &Path, name: &str, id: Uuid) -> Result<String> {
    valid_name(name)?;
    if !dir.join(name).exists() {
        return Ok(name.into());
    }
    let candidate = format!("{id}.md");
    if !dir.join(&candidate).exists() {
        return Ok(candidate);
    }
    Err(conflict(
        "Имя и резервное имя файла заняты; выберите другую папку или переименуйте чужую заметку",
    ))
}
fn download(remote: &Remote, id: Uuid) -> Result<Document> {
    let doc: Document = serde_json::from_value(remote.request(
        Method::GET,
        &format!("/v1/diary/files/{id}"),
        None,
    )?)
    .map_err(|_| error("Некорректный файл сервера"))?;
    validate_doc(&doc, id)?;
    Ok(doc)
}
fn validate_doc(doc: &Document, id: Uuid) -> Result<()> {
    valid_name(&doc.file.name)?;
    if doc.file.id != id
        || doc.file.deleted != doc.text.is_none()
        || doc.text.as_ref().is_some_and(|s| {
            s.len() > MAX_TEXT || digest(s) != doc.file.sha256 || id_from_text(s) != Some(id)
        })
    {
        return Err(error("Файл сервера не прошёл проверку"));
    }
    Ok(())
}
fn preserve_conflict(
    root: &Path,
    settings: &Settings,
    dir: &Path,
    m: &mut Manifest,
    name: String,
    local: Option<String>,
    current: Document,
) -> Result<()> {
    let id = current.file.id;
    let copy = format!(".pts-conflict-{id}-{}.md", current.file.revision);
    if let Some(text) = &current.text {
        let path = dir.join(&copy);
        if !path.exists() {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|_| error("Не удалось сохранить серверную конфликтную копию"))?;
            f.write_all(text.as_bytes())
                .map_err(|_| error("Не удалось записать конфликт"))?;
            f.sync_all()
                .map_err(|_| error("Не удалось сохранить конфликт"))?;
        }
    }
    sync_directory(dir)?;
    if let Some(previous) = m.conflicts.get(&id) {
        write_json(
            &root.join(format!("sync-diary-conflict-{}.json", Uuid::new_v4())),
            previous,
        )?;
    }
    m.conflicts.insert(
        id,
        FileConflict {
            id,
            name,
            local_hash: local.as_deref().map(digest),
            local_text: local,
            current,
            copy_name: copy,
        },
    );
    save(root, settings, m)
}
fn install(
    root: &Path,
    settings: &Settings,
    dir: &Path,
    m: &mut Manifest,
    doc: Document,
    local: Option<(String, String)>,
) -> Result<()> {
    let id = doc.file.id;
    let previous = m.entries.get(&id).cloned();
    if doc.file.deleted {
        if let Some((name, text)) = local {
            if previous.as_ref().and_then(|e| e.local_hash.as_deref())
                != Some(digest(&text).as_str())
            {
                return preserve_conflict(root, settings, dir, m, name, Some(text), doc);
            }
            if digest(&read_file(&dir.join(&name))?) != digest(&text) {
                return Err(conflict("Файл изменился перед удалением"));
            }
            fs::rename(
                dir.join(&name),
                dir.join(format!(".pts-deleted-{id}-{}.md", Uuid::new_v4())),
            )
            .map_err(|_| error("Не удалось переместить удалённый файл в локальный архив"))?;
        }
        sync_directory(dir)?;
        m.entries.insert(
            id,
            Entry {
                local_name: doc.file.name.clone(),
                remote: doc.file,
                local_hash: None,
            },
        );
        return save(root, settings, m);
    }
    let text = with_identity(id, doc.text.as_deref().unwrap())?;
    let name = if let Some((name, old)) = local {
        if previous.as_ref().and_then(|e| e.local_hash.as_deref()) != Some(digest(&old).as_str())
            && old != text
        {
            return preserve_conflict(root, settings, dir, m, name, Some(old), doc);
        }
        if name != doc.file.name && previous.as_ref().is_some_and(|e| e.local_name != name) {
            return preserve_conflict(root, settings, dir, m, name, Some(old), doc);
        }
        if name == doc.file.name {
            if old != text {
                publish(dir, &name, &text, Some(&digest(&old)))?;
            }
            name
        } else {
            let target = absent_name(dir, &doc.file.name, id)?;
            publish(dir, &target, &text, None)?;
            if digest(&read_file(&dir.join(&name))?) != digest(&old) {
                return Err(conflict(
                    "Переименованный файл изменился во время синхронизации; обе копии сохранены",
                ));
            }
            fs::rename(
                dir.join(&name),
                dir.join(format!(".pts-renamed-{id}-{}.md", Uuid::new_v4())),
            )
            .map_err(|_| error("Не удалось завершить переименование"))?;
            target
        }
    } else {
        let target = absent_name(dir, &doc.file.name, id)?;
        publish(dir, &target, &text, None)?;
        target
    };
    sync_directory(dir)?;
    m.entries.insert(
        id,
        Entry {
            remote: doc.file,
            local_name: name,
            local_hash: Some(digest(&text)),
        },
    );
    save(root, settings, m)
}
fn send_pending(
    root: &Path,
    settings: &Settings,
    remote: &Remote,
    dir: &Path,
    m: &mut Manifest,
    id: Uuid,
) -> Result<()> {
    let attempt = m
        .pending
        .get(&id)
        .cloned()
        .ok_or_else(|| error("Нет запроса"))?;
    match remote.request(
        Method::PUT,
        &format!("/v1/diary/files/{id}"),
        Some(&attempt.body),
    ) {
        Ok(value) => {
            let doc: Document =
                serde_json::from_value(value).map_err(|_| error("Неверный ответ сохранения"))?;
            validate_doc(&doc, id)?;
            // Acknowledgement updates only the captured local baseline. Edits made
            // while HTTP was in flight remain dirty for the next run.
            m.entries.insert(
                id,
                Entry {
                    remote: doc.file,
                    local_name: attempt.local_name,
                    local_hash: attempt.local_hash,
                },
            );
            m.pending.remove(&id);
            save(root, settings, m)
        }
        Err(e) if matches!(e.code, ErrorCode::Conflict) && e.current.is_some() => {
            let doc: Document = serde_json::from_value(e.current.clone().unwrap())
                .map_err(|_| error("Неверный конфликт сервера"))?;
            validate_doc(&doc, id)?;
            let known = HashSet::from([id]);
            let actual = scan(dir, &known)?.remove(&id);
            let (name, text) = actual
                .map(|(n, t)| (n, Some(t)))
                .unwrap_or((attempt.local_name, None));
            m.pending.remove(&id);
            preserve_conflict(root, settings, dir, m, name, text, doc)
        }
        Err(e) => Err(e),
    }
}

pub(super) fn run(
    root: &Path,
    settings: &Settings,
    remote: &Remote,
    params: &Value,
) -> Result<Value> {
    let dir = folder(settings)?;
    let mut m = load(root, settings)?;
    for id in m.pending.keys().copied().collect::<Vec<_>>() {
        send_pending(root, settings, remote, &dir, &mut m, id)?;
    }
    let listing = remote.request(Method::GET, "/v1/diary/files", None)?;
    let metas: Vec<Meta> = serde_json::from_value(listing["files"].clone())
        .map_err(|_| error("Неверный список дневника"))?;
    if metas.len() > 50_000 {
        return Err(error("Слишком много файлов дневника"));
    }
    let known: HashSet<_> = metas
        .iter()
        .map(|f| f.id)
        .chain(m.entries.keys().copied())
        .collect();
    let mut local = scan(&dir, &known)?;
    for id in m.conflicts.keys().copied().collect::<Vec<_>>() {
        let fresh = download(remote, id)?;
        let fallback = m.conflicts[&id].name.clone();
        let (name, text) = local
            .get(&id)
            .cloned()
            .map(|(n, t)| (n, Some(t)))
            .unwrap_or((fallback, None));
        preserve_conflict(root, settings, &dir, &mut m, name, text, fresh)?;
    }
    // Missing frontmatter in a previously managed path is not a deletion.
    for (id, entry) in &m.entries {
        if !local.contains_key(id) && dir.join(&entry.local_name).exists() {
            // Legacy names can be reused after deletion. An acknowledged
            // tombstone owns no local inode; a separately identified live
            // document may legitimately occupy its former name. Keep the
            // identity check for every live managed entry unchanged.
            let reused_deleted_name = entry.remote.deleted
                && entry.local_hash.is_none()
                && local
                    .iter()
                    .any(|(other_id, (name, _))| other_id != id && name == &entry.local_name);
            if reused_deleted_name {
                continue;
            }
            return Err(conflict(
                "Управляемый файл потерял pts_file_id. Восстановите frontmatter перед синхронизацией",
            ));
        }
    }
    let confirmed: HashSet<Uuid> = serde_json::from_value(
        params
            .get("confirm_deletions")
            .cloned()
            .unwrap_or(json!([])),
    )
    .map_err(|_| error("Неверное подтверждение удаления"))?;
    let mut deletions = vec![];
    let mut sent = 0;
    let mut received = 0;
    for meta in metas {
        valid_name(&meta.name)?;
        let id = meta.id;
        if m.conflicts.contains_key(&id) {
            continue;
        }
        let old = m.entries.get(&id).cloned();
        let current = local.remove(&id);
        if let Some(entry) = &old {
            let dirty = match &current {
                Some((name, text)) => {
                    entry.local_hash.as_deref() != Some(digest(text).as_str())
                        || name != &entry.local_name
                }
                None => entry.local_hash.is_some(),
            };
            if dirty {
                if current.is_none() && !confirmed.contains(&id) {
                    deletions.push(json!({"id":id,"name":entry.local_name}));
                    continue;
                }
                let (name, text) = current
                    .clone()
                    .map(|(n, t)| (n, Some(t)))
                    .unwrap_or((entry.local_name.clone(), None));
                let body = json!({"request_id":Uuid::new_v4(),"base_revision":entry.remote.revision,"name":name,"text":text,"deleted":text.is_none()});
                m.pending.insert(
                    id,
                    Attempt {
                        body,
                        local_name: name,
                        local_hash: text.as_deref().map(digest),
                    },
                );
                save(root, settings, &m)?;
                send_pending(root, settings, remote, &dir, &mut m, id)?;
                sent += 1;
                continue;
            }
            if entry.remote.revision == meta.revision {
                continue;
            }
        }
        let doc = download(remote, id)?;
        install(root, settings, &dir, &mut m, doc, current)?;
        received += 1;
    }
    Ok(json!({"sent":sent,"received":received,"conflicts":m.conflicts.len(),"deletions":deletions}))
}
pub(super) fn has_conflicts(root: &Path, settings: &Settings) -> Result<bool> {
    if settings.server_id.is_none() || settings.diary_folder.is_empty() {
        return Ok(false);
    }
    Ok(!load(root, settings)?.conflicts.is_empty())
}
pub(super) fn conflicts(root: &Path, settings: &Settings) -> Result<Vec<Value>> {
    if settings.server_id.is_none() || settings.diary_folder.is_empty() {
        return Ok(vec![]);
    }
    Ok(load(root, settings)?
        .conflicts
        .values()
        .map(|c| json!(c))
        .collect())
}
pub(super) fn resolve(
    root: &Path,
    settings: &Settings,
    remote: &Remote,
    params: &Value,
) -> Result<Value> {
    let dir = folder(settings)?;
    let mut m = load(root, settings)?;
    let id: Uuid =
        serde_json::from_value(params["id"].clone()).map_err(|_| error("Неверный ID"))?;
    let c = m
        .conflicts
        .get(&id)
        .cloned()
        .ok_or_else(|| error("Конфликт не найден"))?;
    if let Some(version) = params["conflict_version"].as_str() {
        let hash = pts_storage::hash(
            &serde_json::to_vec(&json!(&c)).map_err(|cause| error(cause.to_string()))?,
        );
        if version != hash {
            return Err(conflict("Конфликт изменился. Сравните актуальные версии"));
        }
    }
    let actual = scan(&dir, &HashSet::from([id]))?.remove(&id);
    let actual_hash = actual.as_ref().map(|(_, t)| digest(t));
    if actual_hash != c.local_hash {
        return Err(conflict(
            "Локальный файл изменился. Повторите синхронизацию и обновите конфликт",
        ));
    }
    let fresh = download(remote, id)?;
    if fresh.file.revision != c.current.file.revision {
        let (name, text) = actual.map(|(n, t)| (n, Some(t))).unwrap_or((c.name, None));
        preserve_conflict(root, settings, &dir, &mut m, name, text, fresh)?;
        return Err(conflict(
            "Серверная версия изменилась. Выберите актуальные варианты",
        ));
    }
    match params["choice"].as_str() {
        Some("local") => {
            let (name, text) = actual.map(|(n, t)| (n, Some(t))).unwrap_or((c.name, None));
            let body = json!({"request_id":Uuid::new_v4(),"base_revision":fresh.file.revision,"name":name,"text":text,"deleted":text.is_none()});
            m.pending.insert(
                id,
                Attempt {
                    body,
                    local_name: name,
                    local_hash: text.as_deref().map(digest),
                },
            );
            m.conflicts.remove(&id);
            save(root, settings, &m)?;
            send_pending(root, settings, remote, &dir, &mut m, id)?;
        }
        Some("server") => {
            m.conflicts.remove(&id);
            if let Some(entry) = m.entries.get_mut(&id) {
                entry.local_hash = actual_hash;
                entry.local_name = actual
                    .as_ref()
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| c.name.clone());
            }
            install(root, settings, &dir, &mut m, fresh, actual)?;
        }
        _ => return Err(error("Выберите локальную или серверную версию")),
    }
    Ok(json!({"resolved":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_diary_identity_remains_readable_without_rewriting() {
        let id = Uuid::new_v4();
        let text = format!("---\nltt_file_id: {id}\n---\n\nOld note");
        assert_eq!(id_from_text(&text), Some(id));
        assert_eq!(with_identity(id, &text).unwrap(), text);
        assert!(with_identity(Uuid::new_v4(), &text).is_err());
        assert!(
            with_identity(id, "New note")
                .unwrap()
                .contains("pts_file_id:")
        );
    }

    fn settings(dir: &Path) -> Settings {
        Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.to_string_lossy().into(),
            ..Default::default()
        }
    }
    fn document(id: Uuid, revision: u64, text: &str) -> Document {
        Document {
            file: Meta {
                id,
                recording_id: Uuid::new_v4(),
                kind: "processed".into(),
                name: "note.md".into(),
                revision,
                sha256: digest(text),
                deleted: false,
                updated_at: "2026-12-10T00:00:00Z".into(),
            },
            text: Some(text.into()),
        }
    }
    #[test]
    fn publish_checks_cas_preserves_previous_inode_and_never_overwrites_foreign_file() {
        let dir = tempfile::Builder::new()
            .prefix(".pts-diary-test-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .unwrap();
        publish(dir.path(), "note.md", "original", None).unwrap();
        assert!(publish(dir.path(), "note.md", "foreign overwrite", None).is_err());
        assert!(publish(dir.path(), "note.md", "stale overwrite", Some("wrong")).is_err());
        assert_eq!(read_file(&dir.path().join("note.md")).unwrap(), "original");
        publish(dir.path(), "note.md", "edited", Some(&digest("original"))).unwrap();
        assert_eq!(read_file(&dir.path().join("note.md")).unwrap(), "edited");
        let backups: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".pts-previous-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(read_file(&backups[0].path()).unwrap(), "original");
    }
    #[test]
    fn scan_tracks_renames_ignores_foreign_ids_and_rejects_duplicate_or_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let text = with_identity(id, "note").unwrap();
        fs::write(dir.path().join("renamed.md"), &text).unwrap();
        fs::write(
            dir.path().join("foreign.md"),
            with_identity(Uuid::new_v4(), "private").unwrap(),
        )
        .unwrap();
        let found = scan(dir.path(), &HashSet::from([id])).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[&id].0, "renamed.md");
        fs::write(dir.path().join("duplicate.md"), &text).unwrap();
        assert!(scan(dir.path(), &HashSet::from([id])).is_err());
        fs::remove_file(dir.path().join("duplicate.md")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("renamed.md"), dir.path().join("alias.md"))
            .unwrap();
        assert!(scan(dir.path(), &HashSet::from([id])).is_err());
    }
    #[test]
    fn conflict_refresh_keeps_both_original_versions_and_remote_delete_archives_local() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let settings = settings(dir.path());
        let id = Uuid::new_v4();
        let local = with_identity(id, "local").unwrap();
        let remote = with_identity(id, "server").unwrap();
        let mut m = Manifest::default();
        preserve_conflict(
            root.path(),
            &settings,
            dir.path(),
            &mut m,
            "note.md".into(),
            Some(local.clone()),
            document(id, 1, &remote),
        )
        .unwrap();
        preserve_conflict(
            root.path(),
            &settings,
            dir.path(),
            &mut m,
            "note.md".into(),
            Some("later local".into()),
            document(id, 2, &remote),
        )
        .unwrap();
        let history: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("sync-diary-conflict-")
            })
            .collect();
        assert_eq!(history.len(), 1);
        let archived: FileConflict = read_json(&history[0].path()).unwrap();
        assert_eq!(archived.local_text.as_deref(), Some(local.as_str()));
        assert_eq!(archived.current.text.as_deref(), Some(remote.as_str()));
        m.conflicts.clear();
        publish(dir.path(), "note.md", &local, None).unwrap();
        let mut doc = document(id, 3, &local);
        m.entries.insert(
            id,
            Entry {
                remote: doc.file.clone(),
                local_name: "note.md".into(),
                local_hash: Some(digest(&local)),
            },
        );
        doc.file.deleted = true;
        doc.text = None;
        install(
            root.path(),
            &settings,
            dir.path(),
            &mut m,
            doc,
            Some(("note.md".into(), local.clone())),
        )
        .unwrap();
        assert!(!dir.path().join("note.md").exists());
        assert!(fs::read_dir(dir.path()).unwrap().flatten().any(|e| {
            e.file_name().to_string_lossy().starts_with(".pts-deleted-")
                && fs::read_to_string(e.path()).unwrap() == local
        }));
    }
}

/// Import only identity/baselines, never Markdown content into the binary namespace.
pub(super) fn asset_baselines(
    root: &Path,
    settings: &Settings,
) -> Result<Vec<(Uuid, String, Option<String>, String, u64)>> {
    let m = load(root, settings)?;
    if !m.pending.is_empty() || !m.conflicts.is_empty() {
        return Err(conflict(
            "Завершите прежнюю синхронизацию дневника перед обновлением формата",
        ));
    }
    let actual = scan(&folder(settings)?, &m.entries.keys().copied().collect())?;
    Ok(m.entries
        .into_iter()
        .map(|(id, e)| {
            let path = actual
                .get(&id)
                .map(|(name, _)| name.clone())
                .unwrap_or(e.local_name);
            (id, path, e.local_hash, e.remote.name, e.remote.revision)
        })
        .collect())
}

pub(super) fn has_manifest(root: &Path, settings: &Settings) -> Result<bool> {
    Ok(manifest_path(root, settings)?.exists())
}
