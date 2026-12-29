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
mod tests {
    use super::*;
    #[test]
    fn binary_tree_and_paths_and_inode_protection() {
        let d = tempfile::tempdir().unwrap();
        let s = Settings {
            diary_folder: d.path().to_str().unwrap().into(),
            ..Default::default()
        };
        let base = folder(&s).unwrap();
        fs::create_dir(d.path().join("Recordings")).unwrap();
        let bytes = [0, 255, 1, 128, 0];
        fs::write(d.path().join("Recordings/аудио.mp3"), bytes).unwrap();
        assert_eq!(
            scan(&base).unwrap()["Recordings/аудио.mp3"],
            (pts_storage::hash(&bytes), 5)
        );
        for p in [
            "../escape",
            "/absolute",
            "a//b",
            "a/../b",
            "a\\b",
            ".pts-hidden/x",
        ] {
            assert!(validate_path(p).is_err());
        }
        std::os::unix::fs::symlink("/tmp", d.path().join("escape")).unwrap();
        assert!(scan(&base).is_err());
        fs::remove_file(d.path().join("escape")).unwrap();
        fs::hard_link(
            d.path().join("Recordings/аудио.mp3"),
            d.path().join("hard.mp3"),
        )
        .unwrap();
        assert!(scan(&base).is_err());
    }
    #[test]
    fn publish_keeps_binary_previous_version_and_never_clobbers() {
        let d = tempfile::tempdir().unwrap();
        let r = tempfile::tempdir().unwrap();
        let s = Settings {
            diary_folder: d.path().to_str().unwrap().into(),
            ..Default::default()
        };
        let base = folder(&s).unwrap();
        let spool = r.path().join("bytes");
        fs::write(&spool, [255, 0, 254]).unwrap();
        publish(&base, "Notes/заметка.md", &spool, None).unwrap();
        assert!(publish(&base, "Notes/заметка.md", &spool, None).is_err());
        let old = read_local(&base, "Notes/заметка.md").unwrap().0;
        fs::write(&spool, [128, 0, 127]).unwrap();
        assert!(publish(&base, "Notes/заметка.md", &spool, Some("stale")).is_err());
        publish(&base, "Notes/заметка.md", &spool, Some(&old)).unwrap();
        assert_eq!(
            fs::read(d.path().join("Notes/заметка.md")).unwrap(),
            [128, 0, 127]
        );
        assert!(
            fs::read_dir(d.path().join("Notes"))
                .unwrap()
                .flatten()
                .any(|e| e
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pts-previous-")
                    && fs::read(e.path()).unwrap() == [255, 0, 254])
        );
    }
    #[test]
    fn workspace_filesystem_publish_archive_and_rename_preserve_bytes() {
        let d = tempfile::Builder::new()
            .prefix(".pts-assets-test-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let spool = root.path().join("bytes");
        let s = Settings {
            diary_folder: d.path().to_str().unwrap().into(),
            ..Default::default()
        };
        let base = folder(&s).unwrap();
        fs::write(&spool, [255, 0, 1]).unwrap();
        publish(&base, "Notes/note.md", &spool, None).unwrap();
        let old = read_local(&base, "Notes/note.md").unwrap().0;
        fs::write(&spool, [128, 0, 2]).unwrap();
        publish(&base, "Notes/note.md", &spool, Some(&old)).unwrap();
        let new = read_local(&base, "Notes/note.md").unwrap().0;
        publish(&base, "Notes/renamed.md", &spool, None).unwrap();
        archive(&base, "Notes/note.md", &new).unwrap();
        assert_eq!(
            fs::read(d.path().join("Notes/renamed.md")).unwrap(),
            [128, 0, 2]
        );
        assert!(!d.path().join("Notes/note.md").exists());
    }
    #[test]
    fn durable_pending_captures_binary_snapshot_and_server_namespace() {
        let r = tempfile::tempdir().unwrap();
        let d = tempfile::tempdir().unwrap();
        let s = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: d.path().to_str().unwrap().into(),
            ..Default::default()
        };
        let base = folder(&s).unwrap();
        fs::write(d.path().join("recording.mp3"), [255, 0, 128]).unwrap();
        let actual = read_local(&base, "recording.mp3").unwrap();
        let id = Uuid::new_v4();
        let mut m = Manifest::default();
        prepare(
            r.path(),
            &s,
            &base,
            &mut m,
            id,
            0,
            "recording.mp3".into(),
            Some(actual),
        )
        .unwrap();
        let restored = load(r.path(), &s).unwrap();
        let p = &restored.pending[&id];
        fs::write(d.path().join("recording.mp3"), b"later edit").unwrap();
        assert_eq!(fs::read(r.path().join(&p.spool)).unwrap(), [255, 0, 128]);
        assert_eq!(p.request_id, m.pending[&id].request_id);
        let other = Settings {
            server_id: Some(Uuid::new_v4()),
            ..s
        };
        assert!(load(r.path(), &other).unwrap().pending.is_empty());
    }
}

#[cfg(test)]
pub(super) mod http_tests {
    use super::*;
    use std::{net::TcpListener, thread};
    type Exchange = (&'static str, &'static str, u16, Vec<u8>);
    pub(crate) fn peer(
        script: Vec<Exchange>,
    ) -> (String, thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for (method, path, status, mut body) in script {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let (end, length, route) = loop {
                    let mut buf = [0; 4096];
                    let n = socket.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let line = header.lines().next().unwrap();
                        assert!(
                            line.starts_with(&format!("{method} {path}")),
                            "unexpected {line}"
                        );
                        let length = header
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        break (end + 4, length, line.to_string());
                    }
                };
                while bytes.len() < end + length {
                    let mut buf = [0; 4096];
                    let n = socket.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                }
                if let Ok(mut value) = serde_json::from_slice::<Value>(&body) {
                    if value["reflect_path"] == true {
                        let uri = route.split_whitespace().nth(1).unwrap();
                        let url = Url::parse(&format!("http://mock{uri}")).unwrap();
                        value["file"]["path"] =
                            json!(url.query_pairs().find(|(k, _)| k == "path").unwrap().1);
                        body = serde_json::to_vec(&value).unwrap();
                    }
                }
                seen.push((route, bytes[end..end + length].to_vec()));
                if status == 0 {
                    continue;
                }
                write!(
                    socket,
                    "HTTP/1.1 {status} test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                socket.write_all(&body).unwrap();
            }
            seen
        });
        (origin, handle)
    }
    fn json_bytes(value: Value) -> Vec<u8> {
        serde_json::to_vec(&value).unwrap()
    }
    fn meta(id: Uuid, path: &str, revision: u64, bytes: &[u8]) -> Meta {
        Meta {
            id,
            path: path.into(),
            revision,
            sha256: pts_storage::hash(bytes),
            size: bytes.len() as u64,
            kind: "audio".into(),
            recording_id: None,
            deleted: false,
            updated_at: "2026-12-16T00:00:00Z".into(),
        }
    }
    #[test]
    fn downloads_that_meet_a_local_prefix_conflict_preserve_both_files() {
        for (local_path, remote_path, choice) in [
            ("sample/note.md", "sample", "server"),
            ("sample", "sample/note.md", "local"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let mut s = Settings {
                server_id: Some(Uuid::new_v4()),
                diary_folder: dir.path().to_str().unwrap().into(),
                token: "test-key".into(),
                allow_loopback_http: true,
                ..Default::default()
            };
            let local = dir.path().join(local_path);
            fs::create_dir_all(local.parent().unwrap()).unwrap();
            fs::write(&local, b"local").unwrap();
            let remote_meta = meta(Uuid::new_v4(), remote_path, 1, b"remote");
            let listing = (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[remote_meta]})),
            );
            let download = ("GET", "/v1/diary/assets/", 200, b"remote".to_vec());
            let (origin, handle) = peer(vec![listing.clone(), download.clone()]);
            s.origin = origin;
            let remote = Remote::new(s.clone()).unwrap();
            let result = run(root.path(), &s, &remote, &json!({})).unwrap();
            handle.join().unwrap();
            assert_eq!(result["conflicts"], 1);
            let conflict = load(root.path(), &s)
                .unwrap()
                .conflicts
                .into_values()
                .next()
                .unwrap();
            assert_eq!(conflict.name, local_path);
            assert_eq!(fs::read(&local).unwrap(), b"local");
            assert_eq!(
                fs::read(dir.path().join(&conflict.copy_name)).unwrap(),
                b"remote"
            );

            let id = conflict.id;
            let write_or_read = if choice == "local" {
                (
                    "PUT",
                    "/v1/diary/assets/",
                    200,
                    json_bytes(json!({"file":meta(id,"",1,b"local"),"reflect_path":true})),
                )
            } else {
                download
            };
            let (origin, handle) = peer(vec![listing, write_or_read]);
            s.origin = origin;
            let remote = Remote::new(s.clone()).unwrap();
            resolve(
                root.path(),
                &s,
                &remote,
                &json!({ "id": id, "choice": choice }),
            )
            .unwrap();
            handle.join().unwrap();
            let manifest = load(root.path(), &s).unwrap();
            assert!(manifest.conflicts.is_empty());
            if choice == "local" {
                let path = &manifest.entries[&id].path;
                assert!(!path.contains('/'));
                assert_eq!(fs::read(dir.path().join(path)).unwrap(), b"local");
            } else {
                assert_eq!(fs::read(dir.path().join(remote_path)).unwrap(), b"remote");
            }
            assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
                let entry = entry.unwrap();
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pts-previous-")
                    && fs::read(entry.path()).unwrap() == b"local"
            }));
        }
    }

    #[test]
    fn blocked_projections_do_not_send_or_infer_local_deletions() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().to_str().unwrap().into(),
            token: "test-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        let parent = meta(Uuid::new_v4(), "sample", 1, b"parent");
        let child = meta(Uuid::new_v4(), "sample/note.md", 1, b"child");
        let mut m = Manifest::default();
        for remote in [&parent, &child] {
            m.entries.insert(
                remote.id,
                Entry {
                    remote: remote.clone(),
                    path: remote.path.clone(),
                    hash: Some(remote.sha256.clone()),
                },
            );
        }
        prepare(
            root.path(),
            &s,
            &folder(&s).unwrap(),
            &mut m,
            parent.id,
            1,
            parent.path.clone(),
            None,
        )
        .unwrap();
        let request_id = m.pending[&parent.id].request_id;
        fs::create_dir(dir.path().join("sample")).unwrap();
        fs::write(dir.path().join("sample/local.md"), b"local").unwrap();
        let (origin, handle) = peer(vec![(
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[parent,child],"projection_conflicts":[parent.id,child.id]})),
        )]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        let result = run(
            root.path(),
            &s,
            &remote,
            &json!({"confirm_deletions":[child.id]}),
        )
        .unwrap();
        assert_eq!(handle.join().unwrap().len(), 1);
        assert_eq!(result["sent"], 0);
        assert_eq!(result["received"], 0);
        assert_eq!(result["deletions"], json!([]));
        assert_eq!(result["projection_conflicts"].as_array().unwrap().len(), 2);
        assert_eq!(
            load(root.path(), &s).unwrap().pending[&parent.id].request_id,
            request_id
        );
        assert_eq!(
            fs::read(dir.path().join("sample/local.md")).unwrap(),
            b"local"
        );
    }

    #[test]
    fn remote_move_and_delete_leave_room_for_a_replacement_file() {
        for deleted in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let mut s = Settings {
                server_id: Some(Uuid::new_v4()),
                diary_folder: dir.path().to_str().unwrap().into(),
                token: "test-key".into(),
                allow_loopback_http: true,
                ..Default::default()
            };
            fs::create_dir(dir.path().join("sample")).unwrap();
            fs::write(dir.path().join("sample/old.md"), b"old bytes").unwrap();
            let original = meta(Uuid::new_v4(), "sample/old.md", 1, b"old bytes");
            let mut manifest = Manifest::default();
            manifest.entries.insert(
                original.id,
                Entry {
                    path: original.path.clone(),
                    hash: Some(original.sha256.clone()),
                    remote: original.clone(),
                },
            );
            save(root.path(), &s, &manifest).unwrap();
            let replacement = meta(Uuid::new_v4(), "sample", 1, b"replacement");
            let mut changed = meta(
                original.id,
                if deleted { &original.path } else { "z.md" },
                2,
                b"old bytes",
            );
            changed.deleted = deleted;
            let listing = (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[replacement,changed]})),
            );
            let mut script = vec![listing.clone()];
            if !deleted {
                script.push(("GET", "/v1/diary/assets/", 200, b"old bytes".to_vec()));
            }
            script.extend([
                listing,
                ("GET", "/v1/diary/assets/", 200, b"replacement".to_vec()),
            ]);
            let (origin, handle) = peer(script);
            s.origin = origin;
            let remote = Remote::new(s.clone()).unwrap();
            run(root.path(), &s, &remote, &json!({})).unwrap();
            run(root.path(), &s, &remote, &json!({})).unwrap();
            handle.join().unwrap();
            assert_eq!(fs::read(dir.path().join("sample")).unwrap(), b"replacement");
            assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
                let entry = entry.unwrap();
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pts-previous-")
                    && fs::read(entry.path()).unwrap() == b"old bytes"
            }));
        }
    }

    #[test]
    fn occupied_path_conflict_keeps_both_ids_and_resolves_by_safe_rename_or_server_copy() {
        for choice in ["local", "server"] {
            let root = tempfile::tempdir().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let mut settings = Settings {
                server_id: Some(Uuid::new_v4()),
                diary_folder: dir.path().to_str().unwrap().into(),
                token: "test-key".into(),
                allow_loopback_http: true,
                ..Default::default()
            };
            fs::create_dir(dir.path().join("Notes")).unwrap();
            let mine = [255, 0, 1];
            let theirs = [128, 0, 2];
            let path = "Notes/collision.md";
            fs::write(dir.path().join(path), mine).unwrap();
            let base = folder(&settings).unwrap();
            let own = Uuid::new_v4();
            let occupied = meta(Uuid::new_v4(), path, 5, &theirs);
            let mut m = Manifest::default();
            prepare(
                root.path(),
                &settings,
                &base,
                &mut m,
                own,
                0,
                path.into(),
                Some(read_local(&base, path).unwrap()),
            )
            .unwrap();
            let spool = m.pending[&own].spool.clone();
            let (origin, handle) = peer(vec![
                (
                    "PUT",
                    "/v1/diary/assets/",
                    409,
                    json_bytes(json!({"error":{"code":"PATH_CONFLICT"},"current":occupied})),
                ),
                ("GET", "/v1/diary/assets/", 200, theirs.to_vec()),
            ]);
            settings.origin = origin;
            let remote = Remote::new(settings.clone()).unwrap();
            send_pending(root.path(), &settings, &remote, &base, &mut m, own).unwrap();
            handle.join().unwrap();
            assert!(m.pending.is_empty());
            assert!(m.conflicts[&own].path_conflict);
            assert_eq!(m.conflicts[&own].current.id, occupied.id);
            assert!(root.path().join(spool).exists());
            assert_eq!(fs::read(dir.path().join(path)).unwrap(), mine);
            let script = if choice == "local" {
                vec![
                    (
                        "GET",
                        "/v1/diary/assets",
                        200,
                        json_bytes(json!({"files":[occupied]})),
                    ),
                    (
                        "PUT",
                        "/v1/diary/assets/",
                        200,
                        json_bytes(json!({"file":meta(own,"",1,&mine),"reflect_path":true})),
                    ),
                ]
            } else {
                vec![
                    (
                        "GET",
                        "/v1/diary/assets",
                        200,
                        json_bytes(json!({"files":[occupied]})),
                    ),
                    ("GET", "/v1/diary/assets/", 200, theirs.to_vec()),
                ]
            };
            let (origin, handle) = peer(script);
            settings.origin = origin;
            let remote = Remote::new(settings.clone()).unwrap();
            resolve(
                root.path(),
                &settings,
                &remote,
                &json!({"id":own,"choice":choice}),
            )
            .unwrap();
            let sent = handle.join().unwrap();
            let m = load(root.path(), &settings).unwrap();
            assert!(m.conflicts.is_empty());
            if choice == "local" {
                assert!(m.entries.contains_key(&own));
                let renamed = &m.entries[&own].path;
                assert_ne!(renamed, path);
                assert_eq!(fs::read(dir.path().join(renamed)).unwrap(), mine);
                assert!(sent[1].0.contains(&format!("/v1/diary/assets/{own}?")));
                assert!(sent[1].0.contains("base_revision=0"));
            } else {
                assert!(!m.entries.contains_key(&own));
                assert_eq!(fs::read(dir.path().join(path)).unwrap(), theirs);
            }
        }
    }
    #[test]
    fn legacy_manifest_upgrade_keeps_uuid_frontmatter_and_avoids_duplicate_uploads() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let recording = Uuid::new_v4();
        let name = "2026-12-10-old.processed.md";
        let text = format!("---\npts_file_id: {id}\n---\n\nOld note");
        let mut settings = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().to_str().unwrap().into(),
            token: "test-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        fs::write(dir.path().join(name), &text).unwrap();
        let old = json!({"id":id,"recording_id":recording,"kind":"processed","name":name,"revision":3,"sha256":pts_storage::hash(text.as_bytes()),"deleted":false,"updated_at":"2026-12-10T00:00:00Z"});
        let manifest = root.path().join(format!(
            "sync-diary-{}.json",
            pts_storage::hash(
                format!("{}:{}", settings.server_id.unwrap(), settings.diary_folder).as_bytes()
            )
        ));
        write_json(&manifest,&json!({"entries":{id.to_string():{"remote":old,"local_name":name,"local_hash":pts_storage::hash(text.as_bytes())}},"pending":{},"conflicts":{}})).unwrap();
        let deleted_id = Uuid::new_v4();
        let mut old_deleted = old.clone();
        old_deleted["id"] = json!(deleted_id);
        old_deleted["deleted"] = json!(true);
        old_deleted["sha256"] = json!(pts_storage::hash(&[]));
        let mut legacy_manifest: Value = read_json(&manifest).unwrap();
        legacy_manifest["entries"][deleted_id.to_string()] =
            json!({"remote":old_deleted,"local_name":name,"local_hash":null});
        write_json(&manifest, &legacy_manifest).unwrap();
        let mut tombstone = meta(
            deleted_id,
            &format!("LegacyDeleted/{deleted_id}/{name}"),
            3,
            &[],
        );
        tombstone.deleted = true;
        let asset = meta(id, name, 3, text.as_bytes());
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/files",
                200,
                json_bytes(json!({"files":[old_deleted,old]})),
            ),
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[tombstone,asset]})),
            ),
        ]);
        settings.origin = origin;
        let remote = Remote::new(settings.clone()).unwrap();
        let result = run(root.path(), &settings, &remote, &json!({})).unwrap();
        assert_eq!(result["sent"], 0);
        assert_eq!(result["received"], 0);
        assert_eq!(handle.join().unwrap().len(), 2);
        assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), text);
        let imported = load(root.path(), &settings).unwrap();
        assert_eq!(imported.entries.len(), 2);
        assert!(imported.entries.contains_key(&id));
        assert_eq!(imported.entries[&deleted_id].path, tombstone.path);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        let (origin, handle) = peer(vec![(
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[tombstone,asset]})),
        )]);
        settings.origin = origin;
        let remote = Remote::new(settings.clone()).unwrap();
        assert_eq!(
            run(root.path(), &settings, &remote, &json!({})).unwrap()["sent"],
            0
        );
        handle.join().unwrap();
    }
    #[test]
    fn raw_binary_roundtrip_lost_ack_conflict_rename_and_confirmed_delete() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings {
            server_id: Some(Uuid::new_v4()),
            diary_folder: dir.path().to_str().unwrap().into(),
            token: "test-key".into(),
            allow_loopback_http: true,
            ..Default::default()
        };
        fs::create_dir(dir.path().join("Recordings")).unwrap();
        let original = [0, 255, 1, 128];
        fs::write(dir.path().join("Recordings/аудио.mp3"), original).unwrap();
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[]})),
            ),
            ("PUT", "/v1/diary/assets/", 0, vec![]),
        ]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        assert!(run(root.path(), &s, &remote, &json!({})).is_err());
        let lost = handle.join().unwrap();
        let pending = load(root.path(), &s).unwrap();
        let id = *pending.pending.keys().next().unwrap();
        let first = meta(id, "Recordings/аудио.mp3", 1, &original);
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[first]})),
            ),
            (
                "PUT",
                "/v1/diary/assets/",
                200,
                json_bytes(json!({"file":first})),
            ),
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[first]})),
            ),
        ]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        run(root.path(), &s, &remote, &json!({})).unwrap();
        let retry = handle.join().unwrap();
        assert_eq!(lost[1], retry[1]);
        assert_eq!(retry[1].1, original);
        assert!(load(root.path(), &s).unwrap().pending.is_empty());
        let edited = [255, 0, 9, 8];
        let server = [128, 1, 2, 3, 4];
        fs::write(dir.path().join("Recordings/аудио.mp3"), edited).unwrap();
        let second = meta(id, &first.path, 2, &server);
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[second]})),
            ),
            (
                "PUT",
                "/v1/diary/assets/",
                409,
                json_bytes(json!({"current":second})),
            ),
            ("GET", "/v1/diary/assets/", 200, server.to_vec()),
        ]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        assert_eq!(
            run(root.path(), &s, &remote, &json!({})).unwrap()["conflicts"],
            1
        );
        handle.join().unwrap();
        assert_eq!(fs::read(dir.path().join(&first.path)).unwrap(), edited);
        let c = load(root.path(), &s).unwrap().conflicts[&id].clone();
        assert_eq!(fs::read(dir.path().join(&c.copy_name)).unwrap(), server);
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[second]})),
            ),
            ("GET", "/v1/diary/assets/", 200, server.to_vec()),
        ]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        resolve(
            root.path(),
            &s,
            &remote,
            &json!({"id":id,"choice":"server"}),
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(fs::read(dir.path().join(&first.path)).unwrap(), server);
        fs::rename(
            dir.path().join(&first.path),
            dir.path().join("Recordings/renamed.mp3"),
        )
        .unwrap();
        let third = meta(id, "Recordings/renamed.mp3", 3, &server);
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[second]})),
            ),
            (
                "PUT",
                "/v1/diary/assets/",
                200,
                json_bytes(json!({"file":third})),
            ),
        ]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        assert_eq!(
            run(root.path(), &s, &remote, &json!({})).unwrap()["sent"],
            1
        );
        let sent = handle.join().unwrap();
        assert!(sent[1].0.contains("path=Recordings%2Frenamed.mp3"));
        fs::remove_file(dir.path().join(&third.path)).unwrap();
        let (origin, handle) = peer(vec![(
            "GET",
            "/v1/diary/assets",
            200,
            json_bytes(json!({"files":[third]})),
        )]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        assert_eq!(
            run(root.path(), &s, &remote, &json!({})).unwrap()["deletions"][0]["id"],
            json!(id)
        );
        handle.join().unwrap();
        let mut deleted = third.clone();
        deleted.deleted = true;
        deleted.revision = 4;
        deleted.size = 0;
        deleted.sha256 = pts_storage::hash(&[]);
        let (origin, handle) = peer(vec![
            (
                "GET",
                "/v1/diary/assets",
                200,
                json_bytes(json!({"files":[third]})),
            ),
            (
                "PUT",
                "/v1/diary/assets/",
                200,
                json_bytes(json!({"file":deleted})),
            ),
        ]);
        s.origin = origin;
        let remote = Remote::new(s.clone()).unwrap();
        run(root.path(), &s, &remote, &json!({"confirm_deletions":[id]})).unwrap();
        let sent = handle.join().unwrap();
        assert!(sent[1].1.is_empty());
        assert!(load(root.path(), &s).unwrap().entries[&id].hash.is_none());
    }
}
