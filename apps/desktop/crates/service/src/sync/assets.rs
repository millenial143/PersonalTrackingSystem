//! Binary diary mirror. Separate namespace from legacy Markdown manifests.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::CString,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};
const LIMIT: u64 = 128 * 1024 * 1024;
fn io_error(_: impl std::fmt::Display) -> ApiError {
    error("Не удалось прочитать или сохранить файл дневника")
}
#[derive(Clone, Serialize, Deserialize)]
struct Meta {
    id: Uuid,
    path: String,
    revision: u64,
    sha256: String,
    size: u64,
    kind: String,
    recording_id: Option<Uuid>,
    deleted: bool,
    updated_at: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    remote: Meta,
    path: String,
    hash: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    request_id: Uuid,
    base_revision: u64,
    path: String,
    deleted: bool,
    hash: Option<String>,
    size: u64,
    spool: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Conflict {
    id: Uuid,
    name: String,
    local_hash: Option<String>,
    current: Meta,
    copy_name: String,
    asset: bool,
    #[serde(default)]
    pending: Option<Pending>,
    #[serde(default)]
    path_conflict: bool,
}
#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    entries: BTreeMap<Uuid, Entry>,
    pending: BTreeMap<Uuid, Pending>,
    conflicts: BTreeMap<Uuid, Conflict>,
}
fn manifest_path(root: &Path, s: &Settings) -> Result<PathBuf> {
    Ok(root.join(format!(
        "sync-assets-{}.json",
        pts_storage::hash(
            format!(
                "{}:{}",
                s.server_id.ok_or_else(|| error("Сервер не подключён"))?,
                s.diary_folder
            )
            .as_bytes()
        )
    )))
}
fn load(root: &Path, s: &Settings) -> Result<Manifest> {
    let p = manifest_path(root, s)?;
    if p.exists() {
        read_json(&p)
    } else {
        Ok(Manifest::default())
    }
}
fn save(root: &Path, s: &Settings, m: &Manifest) -> Result<()> {
    write_json(&manifest_path(root, s)?, m)
}
fn validate_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > 1024
        || path.contains('\\')
        || path.chars().any(|c| c.is_control())
        || path.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || p.len() > 255
                || p.starts_with(".pts-")
                || p.starts_with(".ltt-")
        })
    {
        return Err(error("Небезопасный путь дневника"));
    }
    Ok(())
}
fn folder(s: &Settings) -> Result<File> {
    let p = Path::new(&s.diary_folder);
    if s.diary_folder.is_empty()
        || !p.is_absolute()
        || p.canonicalize()
            .map_err(|_| error("Папка дневника недоступна; удаления не отправлены"))?
            != p
    {
        return Err(error("Папка дневника изменилась"));
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(p)
        .map_err(|_| error("Папка дневника недоступна"))
}
fn cstr(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| error("Неверный путь"))
}
fn open_at(dir: &File, name: &str, flags: i32) -> Result<File> {
    let n = cstr(name)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            n.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600,
        )
    };
    if fd < 0 {
        return Err(error("Файл дневника недоступен или небезопасен"));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn parent(base: &File, path: &str, create: bool) -> Result<(File, String)> {
    validate_path(path)?;
    let mut dir = base.try_clone().map_err(io_error)?;
    let parts = path.split('/').collect::<Vec<_>>();
    for component in &parts[..parts.len() - 1] {
        if create {
            let name = cstr(component)?;
            let status = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) };
            if status < 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(error("Не удалось создать папку дневника"));
            }
        }
        dir = open_at(&dir, component, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    Ok((dir, parts.last().unwrap().to_string()))
}
fn regular(file: &File) -> Result<u64> {
    let m = file.metadata().map_err(io_error)?;
    if !m.is_file() || m.nlink() != 1 || m.len() > LIMIT {
        return Err(error("Файл небезопасен или превышает 128 MiB"));
    }
    Ok(m.len())
}
fn hash_reader(mut file: impl Read) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buf = [0; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|_| error("Не удалось прочитать файл полностью"))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > LIMIT {
            return Err(error("Файл превышает 128 MiB"));
        }
        hash.update(&buf[..n]);
    }
    Ok((format!("{:x}", hash.finalize()), size))
}
fn read_local(base: &File, path: &str) -> Result<(String, u64)> {
    let (dir, name) = parent(base, path, false)?;
    let f = open_at(&dir, &name, libc::O_RDONLY)?;
    regular(&f)?;
    hash_reader(f)
}
fn scan(base: &File) -> Result<BTreeMap<String, (String, u64)>> {
    fn walk(
        dir: &File,
        prefix: &str,
        out: &mut BTreeMap<String, (String, u64)>,
        depth: u32,
    ) -> Result<()> {
        if depth > 32 {
            return Err(error("Слишком глубокая папка дневника"));
        }
        for item in fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())).map_err(io_error)? {
            let item = item.map_err(io_error)?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| error("Имя файла должно быть Unicode"))?;
            if name.starts_with(".pts-") || name.starts_with(".ltt-") {
                continue;
            }
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            validate_path(&path)?;
            let f = open_at(dir, &name, libc::O_RDONLY)?;
            let meta = f.metadata().map_err(io_error)?;
            if meta.is_dir() {
                walk(&f, &path, out, depth + 1)?;
            } else {
                regular(&f)?;
                out.insert(path, hash_reader(f)?);
                if out.len() > 50000 {
                    return Err(error("Слишком много файлов дневника"));
                }
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(base, "", &mut out, 0)?;
    Ok(out)
}
fn unsupported(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    )
}
fn rename(dir: &File, from: &str, to: &str, flags: u32) -> Result<()> {
    rename_between(dir, from, dir, to, flags)
}
fn rename_between(from_dir: &File, from: &str, to_dir: &File, to: &str, flags: u32) -> Result<()> {
    let a = cstr(from)?;
    let b = cstr(to)?;
    if unsafe {
        libc::renameat2(
            from_dir.as_raw_fd(),
            a.as_ptr(),
            to_dir.as_raw_fd(),
            b.as_ptr(),
            flags,
        )
    } != 0
    {
        let reason = std::io::Error::last_os_error();
        if !unsupported(&reason) {
            return Err(conflict("Файл изменился или имя занято; версии сохранены"));
        }
        if flags == libc::RENAME_EXCHANGE {
            return Err(error("Файловая система не поддерживает обмен имён"));
        }
        if to.starts_with(".pts-previous-") && !from.starts_with(".pts-") {
            // Capture the exact user inode into an unpredictable private archive
            // name. No user-visible destination is replaced in this fallback.
            if open_at(to_dir, to, libc::O_RDONLY).is_ok() {
                return Err(conflict("Имя архива занято"));
            }
            if unsafe {
                libc::renameat(
                    from_dir.as_raw_fd(),
                    a.as_ptr(),
                    to_dir.as_raw_fd(),
                    b.as_ptr(),
                )
            } != 0
            {
                return Err(error(
                    "Не удалось архивировать файл; выберите папку на файловой системе с поддержкой rename",
                ));
            }
        } else {
            // linkat is exclusive: an external editor winning the destination
            // path keeps its inode. Only our private temporary name is unlinked.
            if unsafe {
                libc::linkat(
                    from_dir.as_raw_fd(),
                    a.as_ptr(),
                    to_dir.as_raw_fd(),
                    b.as_ptr(),
                    0,
                )
            } != 0
            {
                return Err(conflict(
                    "Имя занято или файловая система не поддерживает безопасное создание; копия сохранена в .pts-write",
                ));
            }
            if unsafe { libc::unlinkat(from_dir.as_raw_fd(), a.as_ptr(), 0) } != 0 {
                return Err(error("Файл создан; временное имя осталось в .pts-write"));
            }
        }
    }
    if from_dir.as_raw_fd() != to_dir.as_raw_fd() {
        to_dir.sync_all().map_err(io_error)?;
    }
    from_dir.sync_all().map_err(io_error)
}
fn archive(base: &File, path: &str, expected: &str) -> Result<()> {
    archive_to(base, path, expected, false)
}

fn archive_to(base: &File, path: &str, expected: &str, at_root: bool) -> Result<()> {
    if read_local(base, path)?.0 != expected {
        return Err(conflict("Локальный файл изменился перед перемещением"));
    }
    let (dir, name) = parent(base, path, false)?;
    let destination = if at_root { base } else { &dir };
    let backup = format!(".pts-previous-{}", Uuid::new_v4());
    rename_between(&dir, &name, destination, &backup, libc::RENAME_NOREPLACE)?;
    if hash_reader(open_at(destination, &backup, libc::O_RDONLY)?)?.0 != expected {
        return Err(conflict("Параллельная правка сохранена в .pts-previous"));
    }
    if at_root {
        for dir_path in Path::new(path)
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            let (parent, name) = parent(base, dir_path.to_str().unwrap(), false)?;
            if !remove_empty_dir(&parent, &name)? {
                break;
            }
        }
    }
    Ok(())
}

fn remove_empty_dir(dir: &File, name: &str) -> Result<bool> {
    let leaf = cstr(name)?;
    if unsafe { libc::unlinkat(dir.as_raw_fd(), leaf.as_ptr(), libc::AT_REMOVEDIR) } == 0 {
        dir.sync_all().map_err(io_error)?;
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if matches!(
        err.raw_os_error(),
        Some(libc::ENOENT | libc::ENOTDIR | libc::ENOTEMPTY | libc::EEXIST)
    ) {
        return Ok(false);
    }
    Err(io_error(err))
}

fn path_prefix_collision(a: &str, b: &str) -> bool {
    a != b && (Path::new(a).starts_with(b) || Path::new(b).starts_with(a))
}
fn publish(base: &File, path: &str, spool: &Path, expected: Option<&str>) -> Result<()> {
    let (dir, name) = parent(base, path, true)?;
    let tmp = format!(".pts-write-{}", Uuid::new_v4());
    let mut output = open_at(&dir, &tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(spool)
        .map_err(io_error)?;
    regular(&input)?;
    std::io::copy(&mut input.take(LIMIT + 1), &mut output).map_err(io_error)?;
    output.sync_all().map_err(io_error)?;
    drop(output);
    if let Some(hash) = expected {
        if read_local(base, path)?.0 != hash {
            return Err(conflict(
                "Локальный файл изменился; загруженная версия сохранена в .pts-write",
            ));
        }
        match rename(&dir, &tmp, &name, libc::RENAME_EXCHANGE) {
            Ok(()) => (),
            Err(e) if matches!(e.code, ErrorCode::IntegrationUnavailable) => {
                archive(base, path, hash)?;
                rename(&dir, &tmp, &name, libc::RENAME_NOREPLACE)?;
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        let backup = format!(".pts-previous-{}", Uuid::new_v4());
        rename(&dir, &tmp, &backup, libc::RENAME_NOREPLACE)?;
        if hash_reader(open_at(&dir, &backup, libc::O_RDONLY)?)?.0 != hash {
            return Err(conflict(
                "Параллельная правка сохранена в .pts-previous; проверьте обе версии",
            ));
        }
    } else {
        remove_empty_dir(&dir, &name)?;
        rename(&dir, &tmp, &name, libc::RENAME_NOREPLACE)?;
    }
    Ok(())
}
fn validate(meta: &Meta) -> Result<()> {
    validate_path(&meta.path)?;
    if meta.size > LIMIT
        || meta.revision == 0
        || (!meta.deleted
            && (meta.sha256.len() != 64 || !meta.sha256.bytes().all(|c| c.is_ascii_hexdigit())))
    {
        return Err(error("Некорректные метаданные файла сервера"));
    }
    Ok(())
}
fn fresh_spool(root: &Path) -> Result<(String, File)> {
    let name = format!("sync-asset-bytes-{}", Uuid::new_v4());
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(&name))
        .map_err(io_error)?;
    Ok((name, f))
}
fn discard_spool(root: &Path, name: &str) {
    if name
        .strip_prefix("sync-asset-bytes-")
        .is_some_and(|id| Uuid::parse_str(id).is_ok())
    {
        let _ = fs::remove_file(root.join(name));
    }
}
fn download(root: &Path, remote: &Remote, meta: &Meta) -> Result<String> {
    validate(meta)?;
    let mut url = Url::parse(&format!(
        "{}/v1/diary/assets/{}",
        remote.settings.origin, meta.id
    ))
    .map_err(io_error)?;
    url.query_pairs_mut()
        .append_pair("revision", &meta.revision.to_string());
    let response = remote
        .client
        .get(url)
        .bearer_auth(&remote.settings.token)
        .send()
        .map_err(|_| error("Не удалось загрузить файл дневника"))?;
    if !response.status().is_success() {
        return Err(error("Снимок файла изменился; повторите синхронизацию"));
    }
    let (name, mut spool) = fresh_spool(root)?;
    let mut reader = response.take(LIMIT + 1);
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buf = [0; 65536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|_| error("Файл не получен полностью"))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > LIMIT {
            return Err(error("Файл превышает 128 MiB"));
        }
        spool.write_all(&buf[..n]).map_err(io_error)?;
        hash.update(&buf[..n]);
    }
    spool.sync_all().map_err(io_error)?;
    if size != meta.size || format!("{:x}", hash.finalize()) != meta.sha256 {
        return Err(error("SHA256 или размер полученного файла не совпадает"));
    }
    Ok(name)
}
fn preserve_for(
    root: &Path,
    s: &Settings,
    remote: &Remote,
    base: &File,
    m: &mut Manifest,
    meta: Meta,
    path: String,
    hash: Option<String>,
    id: Uuid,
) -> Result<()> {
    validate(&meta)?;
    let copy = format!(".pts-conflict-{}-{}", meta.id, meta.revision);
    if !meta.deleted {
        if let Ok(existing) = open_at(base, &copy, libc::O_RDONLY) {
            regular(&existing)?;
            if hash_reader(existing)?.0 != meta.sha256 {
                return Err(conflict("Имя конфликтной копии занято"));
            }
        } else {
            let spool = download(root, remote, &meta)?;
            // Hidden copies remain ordinary files and are excluded from uploads.
            let mut target = open_at(base, &copy, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
            let mut input = File::open(root.join(&spool)).map_err(io_error)?;
            std::io::copy(&mut input, &mut target).map_err(io_error)?;
            target.sync_all().map_err(io_error)?;
            base.sync_all().map_err(io_error)?;
            discard_spool(root, &spool);
        }
    }
    let pending = m.conflicts.get(&id).and_then(|c| c.pending.clone());
    let path_conflict = id != meta.id;
    m.conflicts.insert(
        id,
        Conflict {
            id,
            name: path,
            local_hash: hash,
            current: meta,
            copy_name: copy,
            asset: true,
            pending,
            path_conflict,
        },
    );
    save(root, s, m)
}
fn preserve(
    root: &Path,
    s: &Settings,
    remote: &Remote,
    base: &File,
    m: &mut Manifest,
    meta: Meta,
    path: String,
    hash: Option<String>,
) -> Result<()> {
    let id = meta.id;
    preserve_for(root, s, remote, base, m, meta, path, hash, id)
}
fn install(
    root: &Path,
    s: &Settings,
    remote: &Remote,
    base: &File,
    m: &mut Manifest,
    meta: Meta,
    actual: Option<(String, String)>,
) -> Result<()> {
    validate(&meta)?;
    if let Some((path, hash)) = &actual {
        if m.entries.get(&meta.id).and_then(|e| e.hash.as_ref()) != Some(hash) {
            return preserve(
                root,
                s,
                remote,
                base,
                m,
                meta,
                path.clone(),
                Some(hash.clone()),
            );
        }
    }
    if meta.deleted {
        if let Some((path, hash)) = actual {
            archive_to(base, &path, &hash, true)?;
        }
    } else {
        let expected = actual
            .as_ref()
            .filter(|(p, _)| p == &meta.path)
            .map(|(_, h)| h.as_str());
        if expected.is_none() {
            let scan = scan(base)?;
            if let Some((hash, _)) = scan.get(&meta.path) {
                return preserve(
                    root,
                    s,
                    remote,
                    base,
                    m,
                    meta.clone(),
                    meta.path.clone(),
                    Some(hash.clone()),
                );
            }
        }
        let spool = download(root, remote, &meta)?;
        let moving_across_prefix = actual
            .as_ref()
            .is_some_and(|(path, _)| path_prefix_collision(path, &meta.path));
        if moving_across_prefix {
            let (path, hash) = actual.as_ref().unwrap();
            archive_to(base, path, hash, true)?;
        }
        publish(base, &meta.path, &root.join(&spool), expected)?;
        discard_spool(root, &spool);
        if let Some((path, hash)) = actual {
            if path != meta.path && !moving_across_prefix {
                archive_to(base, &path, &hash, true)?;
            }
        }
    }
    m.entries.insert(
        meta.id,
        Entry {
            path: meta.path.clone(),
            hash: if meta.deleted {
                None
            } else {
                Some(meta.sha256.clone())
            },
            remote: meta,
        },
    );
    save(root, s, m)
}
fn send_pending(
    root: &Path,
    s: &Settings,
    remote: &Remote,
    base: &File,
    m: &mut Manifest,
    id: Uuid,
) -> Result<()> {
    let p = m
        .pending
        .get(&id)
        .cloned()
        .ok_or_else(|| error("Нет ожидающего запроса"))?;
    let mut url = Url::parse(&format!("{}/v1/diary/assets/{id}", remote.settings.origin))
        .map_err(io_error)?;
    url.query_pairs_mut()
        .append_pair("request_id", &p.request_id.to_string())
        .append_pair("base_revision", &p.base_revision.to_string())
        .append_pair("path", &p.path)
        .append_pair("deleted", if p.deleted { "true" } else { "false" });
    let mut req = remote
        .client
        .put(url)
        .bearer_auth(&remote.settings.token)
        .header("Content-Type", "application/octet-stream");
    if !p.deleted {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(root.join(&p.spool))
            .map_err(io_error)?;
        regular(&file)?;
        let (hash, size) = hash_reader(file.try_clone().map_err(io_error)?)?;
        if Some(hash) != p.hash || size != p.size {
            return Err(error("Повреждена ожидающая отправка файла"));
        }
        // try_clone shares the offset; open an independent stream after validation.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(root.join(&p.spool))
            .map_err(io_error)?;
        req = req.body(reqwest::blocking::Body::sized(file, p.size));
    } else {
        req = req.body(Vec::<u8>::new());
    }
    let response = req
        .send()
        .map_err(|_| error("Отправка не подтверждена; сохранённый запрос будет повторён"))?;
    let status = response.status();
    let mut bytes = Vec::new();
    response
        .take(1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|_| error("Некорректный ответ отправки файла"))?;
    if status.as_u16() == 409 {
        let meta: Meta = serde_json::from_value(v["current"].clone())
            .map_err(|_| error("Некорректный конфликт файла"))?;
        if meta.id != id && v["error"]["code"].as_str() != Some("PATH_CONFLICT") {
            return Err(error("ID конфликта не совпадает"));
        }
        let local = scan(base)?;
        let actual = local.get(&p.path).map(|v| v.0.clone());
        preserve_for(root, s, remote, base, m, meta, p.path.clone(), actual, id)?;
        m.conflicts.get_mut(&id).unwrap().pending = Some(p.clone());
        m.pending.remove(&id);
        save(root, s, m)?;
        return Ok(());
    }
    if !status.is_success() {
        return Err(error("Сервер отклонил файл; ожидающая отправка сохранена"));
    }
    let meta: Meta = serde_json::from_value(v["file"].clone())
        .map_err(|_| error("Некорректное подтверждение файла"))?;
    validate(&meta)?;
    if meta.id != id
        || meta.path != p.path
        || meta.deleted != p.deleted
        || (!p.deleted && (Some(&meta.sha256) != p.hash.as_ref() || meta.size != p.size))
    {
        return Err(error("Подтверждён другой файл"));
    }
    m.entries.insert(
        id,
        Entry {
            remote: meta,
            path: p.path,
            hash: p.hash,
        },
    );
    m.pending.remove(&id);
    save(root, s, m)?;
    discard_spool(root, &p.spool);
    Ok(())
}
fn prepare(
    root: &Path,
    s: &Settings,
    base: &File,
    m: &mut Manifest,
    id: Uuid,
    revision: u64,
    path: String,
    actual: Option<(String, u64)>,
) -> Result<()> {
    validate_path(&path)?;
    let (spool, hash, size) = if let Some((hash, size)) = actual {
        let (name, mut output) = fresh_spool(root)?;
        let (dir, leaf) = parent(base, &path, false)?;
        let input = open_at(&dir, &leaf, libc::O_RDONLY)?;
        regular(&input)?;
        std::io::copy(&mut input.take(LIMIT + 1), &mut output).map_err(io_error)?;
        output.sync_all().map_err(io_error)?;
        drop(output);
        if hash_reader(File::open(root.join(&name)).map_err(io_error)?)? != (hash.clone(), size) {
            return Err(conflict("Файл изменился при подготовке отправки"));
        }
        (name, Some(hash), size)
    } else {
        (String::new(), None, 0)
    };
    m.pending.insert(
        id,
        Pending {
            request_id: Uuid::new_v4(),
            base_revision: revision,
            path,
            deleted: hash.is_none(),
            hash,
            size,
            spool,
        },
    );
    save(root, s, m)
}
fn read_listing(remote: &Remote) -> Result<(Vec<Meta>, HashSet<Uuid>)> {
    let listing = remote.request(Method::GET, "/v1/diary/assets", None)?;
    let metas = serde_json::from_value(listing["files"].clone())
        .map_err(|_| error("Некорректный список файлов дневника"))?;
    let blocked = listing
        .get("projection_conflicts")
        .map(|ids| {
            serde_json::from_value(ids.clone())
                .map_err(|_| error("Некорректный список конфликтов путей дневника"))
        })
        .transpose()?
        .unwrap_or_default();
    Ok((metas, blocked))
}

pub(super) fn run(root: &Path, s: &Settings, remote: &Remote, params: &Value) -> Result<Value> {
    let base = folder(s)?;
    let mut m = load(root, s)?;
    let upgrading = !manifest_path(root, s)?.exists();
    if upgrading {
        // Flush the old durable request before importing its baseline. An upgrade
        // must never assign a fresh UUID to an already managed Markdown page.
        if super::diary::has_manifest(root, s)? {
            let legacy = super::diary::run(root, s, remote, params)?;
            if legacy["conflicts"].as_u64().unwrap_or(0) > 0
                || legacy["deletions"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())
            {
                return Ok(legacy);
            }
        }
    }
    let (mut metas, mut blocked) = read_listing(remote)?;
    let pending = m
        .pending
        .iter()
        .filter_map(|(id, p)| {
            (!blocked.contains(id)
                && !metas.iter().any(|meta| {
                    blocked.contains(&meta.id)
                        && (p.path == meta.path || path_prefix_collision(&p.path, &meta.path))
                }))
            .then_some(*id)
        })
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        for id in pending {
            send_pending(root, s, remote, &base, &mut m, id)?;
        }
        (metas, blocked) = read_listing(remote)?;
    }
    if metas.len() > 50000 {
        return Err(error("Слишком много файлов дневника"));
    }
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    for meta in &metas {
        validate(meta)?;
        if !ids.insert(meta.id) || (!meta.deleted && !paths.insert(meta.path.clone())) {
            return Err(error("Повторяющийся ID или путь сервера"));
        }
    }
    let mut unbridged_paths = HashSet::new();
    if upgrading || super::diary::has_manifest(root, s)? {
        for (id, mut path, hash, remote_path, revision) in super::diary::asset_baselines(root, s)? {
            if !ids.contains(&id) {
                unbridged_paths.insert(path);
                continue;
            }
            if !upgrading {
                continue;
            }
            if let Some(meta) = metas.iter().find(|f| f.id == id) {
                let mut baseline = meta.clone();
                // A deleted legacy UUID can share its old filename with a live
                // different UUID. Its alias must never claim that live file.
                if hash.is_none() && meta.deleted {
                    path = meta.path.clone();
                    baseline.path = meta.path.clone();
                } else {
                    baseline.path = remote_path;
                }
                baseline.revision = revision;
                if let Some(hash) = &hash {
                    baseline.sha256 = hash.clone();
                }
                m.entries.insert(
                    id,
                    Entry {
                        remote: baseline,
                        path,
                        hash,
                    },
                );
            }
        }
        if upgrading {
            save(root, s, &m)?;
        }
    }
    let blocked_paths: Vec<String> = metas
        .iter()
        .filter(|meta| blocked.contains(&meta.id))
        .map(|meta| meta.path.clone())
        .chain(
            m.entries
                .iter()
                .filter(|(id, _)| blocked.contains(id))
                .map(|(_, e)| e.path.clone()),
        )
        .collect();
    let blocked_hashes: HashSet<_> = m
        .entries
        .iter()
        .filter(|(id, _)| blocked.contains(id))
        .filter_map(|(_, entry)| entry.hash.clone())
        .collect();
    let path_blocked = |path: &str| {
        blocked_paths
            .iter()
            .any(|blocked| blocked == path || path_prefix_collision(blocked, path))
    };
    let mut local = scan(&base)?;
    let mut sent = 0;
    let mut received = 0;
    let mut deletions = Vec::new();
    let confirmed: HashSet<Uuid> = serde_json::from_value(
        params
            .get("confirm_deletions")
            .cloned()
            .unwrap_or(json!([])),
    )
    .map_err(|_| error("Некорректное подтверждение удаления"))?;
    for meta in metas {
        let id = meta.id;
        if blocked.contains(&id) || path_blocked(&meta.path) {
            continue;
        }
        if let Some(c) = m
            .conflicts
            .values()
            .find(|c| c.path_conflict && c.current.id == id)
            .cloned()
        {
            let hash = local.get(&c.name).map(|v| v.0.clone());
            preserve_for(
                root,
                s,
                remote,
                &base,
                &mut m,
                meta,
                c.name.clone(),
                hash,
                c.id,
            )?;
            local.remove(&c.name);
            continue;
        }
        if let Some(c) = m.conflicts.get(&id).cloned() {
            if c.path_conflict {
                // This is the attempted asset's original remote identity. The
                // occupying asset is refreshed separately; never change IDs.
                local.remove(&c.name);
                continue;
            }
            let hash = local.get(&c.name).map(|v| v.0.clone());
            preserve(root, s, remote, &base, &mut m, meta, c.name.clone(), hash)?;
            local.remove(&c.name);
            continue;
        }
        let old = m.entries.get(&id).cloned();
        if old.as_ref().is_some_and(|entry| path_blocked(&entry.path)) {
            continue;
        }
        let mut path = old
            .as_ref()
            .map(|e| e.path.clone())
            .unwrap_or_else(|| meta.path.clone());
        if let Some(entry) = &old {
            if entry.hash.is_some() && !local.contains_key(&path) {
                let candidates = local
                    .iter()
                    .filter(|(path, v)| !path_blocked(path) && Some(&v.0) == entry.hash.as_ref())
                    .map(|(p, _)| p.clone())
                    .collect::<Vec<_>>();
                if candidates.len() == 1 {
                    path = candidates[0].clone();
                }
            }
        }
        let actual = local.remove(&path);
        if let Some(entry) = &old {
            let dirty = actual.as_ref().map(|v| &v.0) != entry.hash.as_ref() || path != entry.path;
            if dirty {
                if actual.is_none() && !confirmed.contains(&id) {
                    deletions.push(json!({"id":id,"name":path}));
                    continue;
                }
                prepare(
                    root,
                    s,
                    &base,
                    &mut m,
                    id,
                    entry.remote.revision,
                    path,
                    actual,
                )?;
                send_pending(root, s, remote, &base, &mut m, id)?;
                sent += 1;
                continue;
            }
            if meta.revision == entry.remote.revision {
                continue;
            }
        }
        if !meta.deleted {
            let blocker = local
                .iter()
                .find(|(other, _)| path_prefix_collision(other, &meta.path))
                .map(|(path, actual)| (path.clone(), actual.clone()));
            if let Some((other, bytes)) = blocker {
                if path_blocked(&other)
                    || unbridged_paths.contains(&other)
                    || m.entries.values().any(|e| e.path == other)
                    || m.conflicts.values().any(|c| c.name == other)
                {
                    continue;
                }
                let local_id = Uuid::new_v4();
                prepare(
                    root,
                    s,
                    &base,
                    &mut m,
                    local_id,
                    0,
                    other.clone(),
                    Some(bytes.clone()),
                )?;
                preserve_for(
                    root,
                    s,
                    remote,
                    &base,
                    &mut m,
                    meta,
                    other.clone(),
                    Some(bytes.0),
                    local_id,
                )?;
                m.conflicts.get_mut(&local_id).unwrap().pending = m.pending.remove(&local_id);
                save(root, s, &m)?;
                local.remove(&other);
                continue;
            }
        }
        install(
            root,
            s,
            remote,
            &base,
            &mut m,
            meta,
            actual.map(|(hash, _)| (path, hash)),
        )?;
        received += 1;
    }
    // New local files have durable UUIDs in the pending manifest before any HTTP.
    let managed: HashSet<String> = m
        .entries
        .values()
        .map(|e| e.path.clone())
        .chain(m.conflicts.values().map(|c| c.name.clone()))
        .chain(m.pending.values().map(|p| p.path.clone()))
        .collect();
    for (path, actual) in local {
        if managed.contains(&path)
            || unbridged_paths.contains(&path)
            || path_blocked(&path)
            || blocked_hashes.contains(&actual.0)
        {
            continue;
        }
        let id = Uuid::new_v4();
        prepare(root, s, &base, &mut m, id, 0, path, Some(actual))?;
        send_pending(root, s, remote, &base, &mut m, id)?;
        sent += 1;
    }
    let mut blocked: Vec<_> = blocked.into_iter().collect();
    blocked.sort_unstable();
    Ok(
        json!({"sent":sent,"received":received,"conflicts":m.conflicts.len(),"deletions":deletions,"assets":true,"projection_conflicts":blocked}),
    )
}
pub(super) fn has_conflicts(root: &Path, settings: &Settings) -> Result<bool> {
    if settings.server_id.is_none() || settings.diary_folder.is_empty() {
        return Ok(false);
    }
    Ok(!load(root, settings)?.conflicts.is_empty())
}
pub(super) fn conflicts(root: &Path, s: &Settings) -> Result<Vec<Value>> {
    if s.server_id.is_none() || s.diary_folder.is_empty() {
        return Ok(vec![]);
    }
    Ok(load(root, s)?
        .conflicts
        .values()
        .map(|c| json!(c))
        .collect())
}
pub(super) fn resolve(root: &Path, s: &Settings, remote: &Remote, params: &Value) -> Result<Value> {
    let base = folder(s)?;
    let mut m = load(root, s)?;
    let id: Uuid =
        serde_json::from_value(params["id"].clone()).map_err(|_| error("Некорректный ID"))?;
    let c = m
        .conflicts
        .get(&id)
        .cloned()
        .ok_or_else(|| error("Конфликт не найден"))?;
    let local = scan(&base)?;
    if let Some(version) = params["conflict_version"].as_str() {
        let hash = pts_storage::hash(
            &serde_json::to_vec(&json!(&c)).map_err(|cause| error(cause.to_string()))?,
        );
        if version != hash {
            return Err(conflict("Конфликт изменился. Сравните актуальные версии"));
        }
    }
    let actual = local.get(&c.name).cloned();
    if actual.as_ref().map(|v| &v.0) != c.local_hash.as_ref() {
        return Err(conflict("Файл изменился; повторите синхронизацию"));
    }
    let (metas, blocked) = read_listing(remote)?;
    if blocked.contains(&id) || blocked.contains(&c.current.id) {
        return Err(conflict(
            "Конфликт путей на сервере требует переименования или удаления файла",
        ));
    }
    let own_remote = metas.iter().find(|f| f.id == id).cloned();
    let fresh = metas
        .into_iter()
        .find(|f| f.id == c.current.id)
        .ok_or_else(|| error("Файл не найден на сервере"))?;
    if fresh.revision != c.current.revision {
        preserve_for(
            root,
            s,
            remote,
            &base,
            &mut m,
            fresh,
            c.name,
            c.local_hash,
            id,
        )?;
        return Err(conflict(
            "Серверная версия изменилась; сравните актуальные варианты",
        ));
    }
    if c.path_conflict {
        let pending = c
            .pending
            .clone()
            .ok_or_else(|| error("Нет сохранённого запроса конфликта пути"))?;
        match params["choice"].as_str() {
            Some("local") => {
                let actual =
                    actual.ok_or_else(|| conflict("Локальный файл удалён; обновите конфликт"))?;
                let suffix = Path::new(&c.name)
                    .extension()
                    .and_then(|v| v.to_str())
                    .filter(|ext| ext.len() < 200)
                    .map(|v| format!(".{v}"))
                    .unwrap_or_default();
                let new_path = format!("local-{}{}", Uuid::new_v4(), suffix);
                prepare(
                    root,
                    s,
                    &base,
                    &mut m,
                    id,
                    pending.base_revision,
                    c.name.clone(),
                    Some(actual.clone()),
                )?;
                let mut attempt = m.pending[&id].clone();
                attempt.path = new_path.clone();
                m.pending.insert(id, attempt.clone());
                save(root, s, &m)?;
                publish(&base, &new_path, &root.join(&attempt.spool), None)?;
                archive_to(&base, &c.name, &actual.0, true)?;
                m.conflicts.remove(&id);
                save(root, s, &m)?;
                send_pending(root, s, remote, &base, &mut m, id)?;
            }
            Some("server") => {
                if !fresh.deleted
                    && local
                        .keys()
                        .any(|path| path != &c.name && path_prefix_collision(path, &fresh.path))
                {
                    return Err(conflict(
                        "Другой локальный файл занимает путь серверной версии",
                    ));
                }
                if let Some((hash, _)) = &actual {
                    archive_to(&base, &c.name, hash, true)?;
                }
                if let Some(own) = own_remote.filter(|meta| meta.id != fresh.id) {
                    install(root, s, remote, &base, &mut m, own, None)?;
                }
                install(root, s, remote, &base, &mut m, fresh, None)?;
                m.conflicts.remove(&id);
                m.pending.remove(&id);
                save(root, s, &m)?;
            }
            _ => return Err(error("Выберите локальную или серверную версию")),
        }
        discard_spool(root, &pending.spool);
        return Ok(json!({"resolved":true,"renamed":params["choice"]=="local"}));
    }
    match params["choice"].as_str() {
        Some("local") => {
            prepare(root, s, &base, &mut m, id, fresh.revision, c.name, actual)?;
            m.conflicts.remove(&id);
            save(root, s, &m)?;
            send_pending(root, s, remote, &base, &mut m, id)?;
        }
        Some("server") => {
            // Establish the exact reviewed local baseline before installing the chosen server copy.
            m.entries.insert(
                id,
                Entry {
                    remote: fresh.clone(),
                    path: c.name.clone(),
                    hash: c.local_hash.clone(),
                },
            );
            m.conflicts.remove(&id);
            install(
                root,
                s,
                remote,
                &base,
                &mut m,
                fresh,
                actual.map(|(h, _)| (c.name, h)),
            )?;
            save(root, s, &m)?;
            if m.conflicts.contains_key(&id) {
                return Err(conflict(
                    "Путь серверной версии занят другим локальным файлом; сохранён новый конфликт",
                ));
            }
        }
        _ => return Err(error("Выберите локальную или серверную версию")),
    }
    if !m.conflicts.contains_key(&id) {
        if let Some(pending) = c.pending {
            discard_spool(root, &pending.spool);
        }
    }
    Ok(json!({"resolved":true}))
}
#[cfg(test)]
#[path = "../../../../../../tests/rust/service/unit/sync_assets_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../../../../../tests/rust/service/unit/sync_assets_http_tests.rs"]
pub(super) mod http_tests;
