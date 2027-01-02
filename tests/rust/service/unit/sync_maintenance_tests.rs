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
