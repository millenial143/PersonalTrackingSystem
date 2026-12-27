use crate::{Error, Result, Shared};
use axum::{
    body::Body,
    extract::State,
    http::{StatusCode, header},
    response::Response,
};
use futures_util::stream;
use rusqlite::{Connection, OpenFlags, backup::Backup};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

const DATABASE: &str = "sync.sqlite3";
const STAGING_PREFIX: &str = "pts-backup-staging-";
const STAGING_SUFFIX_LEN: usize = 24;
const BLOCK: u64 = 512;
static BACKUP_RUNNING: AtomicBool = AtomicBool::new(false);

struct BackupSlot;

impl BackupSlot {
    fn acquire() -> Result<Self> {
        BACKUP_RUNNING
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| {
                Error::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "BACKUP_BUSY",
                    "A backup is in progress",
                )
            })?;
        Ok(Self)
    }
}

impl Drop for BackupSlot {
    fn drop(&mut self) {
        BACKUP_RUNNING.store(false, Ordering::Release);
    }
}

struct Entry {
    path: PathBuf,
    header: tar::Header,
    size: u64,
    sha256: Option<String>,
}

struct Snapshot {
    directory: TempDir,
    _lease: File,
}

struct StreamingEntry {
    file: tokio::fs::File,
    remaining: u64,
    padding: usize,
    integrity: Option<(Sha256, String)>,
}

struct Archive {
    entries: VecDeque<Entry>,
    current: Option<StreamingEntry>,
    _snapshot: Snapshot,
    _slot: BackupSlot,
}

pub(crate) async fn download(State(state): State<Shared>) -> Result<Response> {
    let slot = BackupSlot::acquire()?;
    let (archive, length) = tokio::task::spawn_blocking(move || snapshot(&state.root, slot))
        .await
        .map_err(|_| {
            Error::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "BACKUP_FAILED",
                "Could not prepare backup",
            )
        })??;
    let data = stream::try_unfold(Some(archive), |state| async move {
        match state {
            Some(archive) => archive.next().await.map(Some),
            None => Ok(None),
        }
    });
    Response::builder()
        .header(header::CONTENT_TYPE, "application/x-tar")
        .header(header::CONTENT_LENGTH, length)
        .header(
            header::CONTENT_DISPOSITION,
            "attachment; filename=pts-sync-backup.tar",
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(data))
        .map_err(|_| Error::bad("Invalid backup response"))
}

pub(crate) fn clean_stale_snapshots(root: &Path) -> io::Result<()> {
    for entry in fs::read_dir(root.join("uploads"))? {
        let entry = entry?;
        let name = entry.file_name();
        let targeted = name
            .to_str()
            .and_then(|name| name.strip_prefix(STAGING_PREFIX))
            .is_some_and(|suffix| {
                suffix.len() == STAGING_SUFFIX_LEN
                    && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            });
        if !targeted
            || !entry.file_type()?.is_dir()
            || entry.metadata()?.uid() != unsafe { libc::getuid() }
        {
            continue;
        }
        let lease = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(entry.path())?;
        if lease.try_lock().is_err() {
            continue;
        }
        let files = fs::read_dir(entry.path())?.collect::<io::Result<Vec<_>>>()?;
        let owned_snapshot = files.iter().all(|file| {
            matches!(
                file.file_name().to_str(),
                Some(
                    "sync.sqlite3"
                        | "sync.sqlite3-journal"
                        | "sync.sqlite3-wal"
                        | "sync.sqlite3-shm"
                )
            ) && file.file_type().is_ok_and(|kind| kind.is_file())
                && file
                    .metadata()
                    .is_ok_and(|meta| meta.uid() == unsafe { libc::getuid() } && meta.nlink() == 1)
        });
        if owned_snapshot {
            for file in files {
                fs::remove_file(file.path())?;
            }
            fs::remove_dir(entry.path())?;
        }
    }
    Ok(())
}

fn snapshot(root: &Path, slot: BackupSlot) -> Result<(Archive, u64)> {
    for name in ["audio", "asset_blobs", "uploads"] {
        if !fs::symlink_metadata(root.join(name))?.is_dir() {
            return Err(Error::bad("Unsafe backup directory"));
        }
    }
    let source_path = root.join(DATABASE);
    if !fs::symlink_metadata(&source_path)?.is_file() {
        return Err(Error::bad("Unsafe database path"));
    }
    let temp = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .rand_bytes(STAGING_SUFFIX_LEN)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(root.join("uploads"))?;
    let lease = File::open(temp.path())?;
    lease.try_lock().map_err(io::Error::other)?;
    let staging = Snapshot {
        directory: temp,
        _lease: lease,
    };
    let database = staging.directory.path().join(DATABASE);
    {
        let source = Connection::open_with_flags(source_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        source.busy_timeout(Duration::from_secs(10))?;
        source.execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;")?;
        let mut target = Connection::open(&database)?;
        let backup = Backup::new(&source, &mut target)?;
        let mut last_progress = Instant::now();
        loop {
            use rusqlite::backup::StepResult;
            match backup.step(4096)? {
                StepResult::Done => break,
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => last_progress = Instant::now(),
            }
            if last_progress.elapsed() > Duration::from_secs(60) {
                return Err(Error::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "BACKUP_TIMEOUT",
                    "Could not complete the database snapshot in time",
                ));
            }
        }
        drop(backup);
        target.execute_batch("PRAGMA journal_mode=DELETE;")?;
    }
    let snapshot = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut entries = VecDeque::new();
    entries.push_back(Entry::new(DATABASE, database, None)?);
    let mut audio = snapshot.prepare("SELECT id,audio_bytes,audio_sha256 FROM recordings")?;
    for row in audio.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })? {
        let (id, size, sha) = row?;
        let size = u64::try_from(size).map_err(|_| Error::bad("Invalid stored recording size"))?;
        Uuid::parse_str(&id).map_err(|_| Error::bad("Invalid stored recording ID"))?;
        let name = format!("audio/{id}.mp3");
        entries.push_back(Entry::new(&name, root.join(&name), Some((size, sha)))?);
    }
    let mut blobs = BTreeMap::new();
    let mut versions = snapshot.prepare(
        "SELECT sha256,size FROM diary_assets WHERE deleted=0
         UNION SELECT json_extract(metadata,'$.sha256'),json_extract(metadata,'$.size')
               FROM diary_asset_versions WHERE json_extract(metadata,'$.deleted')=0",
    )?;
    for row in versions.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })? {
        let (sha, size) = row?;
        let size = u64::try_from(size).map_err(|_| Error::bad("Invalid stored asset size"))?;
        if sha.len() != 64
            || !sha
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(Error::bad("Invalid stored asset hash"));
        }
        if blobs
            .insert(sha, size)
            .is_some_and(|existing| existing != size)
        {
            return Err(Error::bad("Inconsistent stored asset size"));
        }
    }
    for (sha, size) in blobs {
        let name = format!("asset_blobs/{sha}");
        entries.push_back(Entry::new(&name, root.join(&name), Some((size, sha)))?);
    }
    let length = entries.iter().try_fold(2 * BLOCK, |total, entry| {
        total
            .checked_add(BLOCK + entry.size.div_ceil(BLOCK) * BLOCK)
            .ok_or_else(|| Error::bad("Backup size is too large"))
    })?;
    Ok((
        Archive {
            entries,
            current: None,
            _snapshot: staging,
            _slot: slot,
        },
        length,
    ))
}

fn open(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Unsafe backup entry"));
    }
    Ok(file)
}

impl Entry {
    fn new(name: &str, path: PathBuf, expected: Option<(u64, String)>) -> Result<Self> {
        let size = open(&path)?.metadata()?.len();
        if expected
            .as_ref()
            .is_some_and(|(expected, _)| size != *expected)
        {
            return Err(Error::bad("Inconsistent backup entry size"));
        }
        let mut header = tar::Header::new_ustar();
        header.set_path(name)?;
        header.set_size(size);
        header.set_mode(0o600);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        Ok(Self {
            path,
            header,
            size,
            sha256: expected.map(|(_, sha)| sha),
        })
    }
}

impl Archive {
    async fn next(mut self) -> io::Result<(Vec<u8>, Option<Self>)> {
        if let Some(current) = self.current.as_mut()
            && current.remaining != 0
        {
            let mut chunk = vec![0; current.remaining.min(65536) as usize];
            current.file.read_exact(&mut chunk).await?;
            current.remaining -= chunk.len() as u64;
            if let Some((digest, _)) = current.integrity.as_mut() {
                digest.update(&chunk);
            }
            return Ok((chunk, Some(self)));
        }
        if let Some(current) = self.current.take() {
            if let Some((digest, expected)) = current.integrity
                && format!("{:x}", digest.finalize()) != expected
            {
                return Err(io::Error::other(
                    "Backup entry failed integrity verification",
                ));
            }
            if current.padding != 0 {
                return Ok((vec![0; current.padding], Some(self)));
            }
        }
        let Some(entry) = self.entries.pop_front() else {
            return Ok((vec![0; (2 * BLOCK) as usize], None));
        };
        let file = tokio::task::spawn_blocking(move || open(&entry.path))
            .await
            .map_err(io::Error::other)??;
        if file.metadata()?.len() != entry.size {
            return Err(io::Error::other("Backup entry changed"));
        }
        let padding = ((BLOCK - entry.size % BLOCK) % BLOCK) as usize;
        self.current = Some(StreamingEntry {
            file: tokio::fs::File::from_std(file),
            remaining: entry.size,
            padding,
            integrity: entry.sha256.map(|expected| (Sha256::new(), expected)),
        });
        Ok((entry.header.as_bytes().to_vec(), Some(self)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_cleanup_keeps_leased_staging_and_other_uploads() {
        let root = tempfile::tempdir().unwrap();
        let uploads = root.path().join("uploads");
        fs::create_dir(&uploads).unwrap();
        let stale = uploads.join(format!(
            "{STAGING_PREFIX}{}",
            "a".repeat(STAGING_SUFFIX_LEN)
        ));
        let active = uploads.join(format!(
            "{STAGING_PREFIX}{}",
            "b".repeat(STAGING_SUFFIX_LEN)
        ));
        let unrelated = uploads.join(format!(
            "{STAGING_PREFIX}{}",
            "c".repeat(STAGING_SUFFIX_LEN)
        ));
        for staging in [&stale, &active, &unrelated] {
            fs::create_dir(staging).unwrap();
            fs::write(staging.join(DATABASE), b"snapshot").unwrap();
        }
        let lease = File::open(&active).unwrap();
        lease.try_lock().unwrap();
        fs::write(unrelated.join("other-data"), b"keep").unwrap();
        clean_stale_snapshots(root.path()).unwrap();
        assert!(!stale.exists());
        assert!(active.join(DATABASE).exists());
        assert!(unrelated.join("other-data").exists());
    }
}
