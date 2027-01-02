use super::*;

#[test]
fn session_compatibility_errors_are_typed_and_private() {
    let data = Path::new("/private/local-data");
    let valid =
        json!({"api_version":API_VERSION,"service_version":SERVICE_VERSION,"data_dir":data});
    assert!(validate_session(&valid, data).is_ok());
    for field in ["api_version", "service_version", "data_dir"] {
        for value in [Value::Null, json!("private-incompatible-value")] {
            let mut opened = valid.clone();
            opened[field] = value;
            let error = validate_session(&opened, data)
                .err()
                .unwrap()
                .into_api(true);
            assert!(matches!(error.code, ErrorCode::IntegrationUnavailable));
            assert!(!error.retryable);
            assert!(error.message.contains("Перезапустите"));
            assert!(!error.message.contains("private"));
        }
    }
}

#[test]
fn transport_errors_keep_profile_privacy_and_auth_denial() {
    let error =
        RpcFailure::from("socket /private/token: permission denied".to_owned()).into_api(true);
    assert!(matches!(error.code, ErrorCode::StorageUnavailable));
    assert!(error.retryable);
    assert_eq!(error.message, "Локальная служба недоступна");
    let owner = RpcFailure::from("owner diagnostic".to_owned()).into_api(false);
    assert_eq!(owner.message, "owner diagnostic");
    let denied = RpcFailure::from("ACCESS_DENIED".to_owned()).into_api(true);
    assert!(matches!(denied.code, ErrorCode::AccessDenied));
    assert!(!denied.retryable);
}

fn private_tempdir() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

#[test]
fn atomic_probe_preserves_unicode_and_revision() {
    let dir = private_tempdir();
    let paths = Paths::new(dir.path(), true).unwrap();
    let first = write_record(&paths, "Проверка UTF-8\nстрока 2").unwrap();
    assert_eq!(first.probe.unwrap().revision, 1);
    let second = write_record(&paths, "Изменено").unwrap();
    assert_eq!(second.probe.unwrap().revision, 2);
    assert_eq!(read_probe(&paths).unwrap().unwrap().text, "Изменено");
    assert_eq!(fs::metadata(&paths.probe).unwrap().mode() & 0o777, 0o600);
}

#[test]
fn corrupt_probe_is_not_overwritten() {
    let dir = private_tempdir();
    let paths = Paths::new(dir.path(), true).unwrap();
    atomic_write(&paths.probe, b"broken").unwrap();
    assert!(write_record(&paths, "new").is_err());
    assert_eq!(fs::read(&paths.probe).unwrap(), b"broken");
}

#[test]
fn probe_symlinks_are_rejected() {
    let dir = private_tempdir();
    let paths = Paths::new(dir.path(), true).unwrap();
    let other = dir.path().join("other.json");
    fs::write(&other, "untouched").unwrap();
    std::os::unix::fs::symlink(&other, &paths.probe).unwrap();
    assert!(write_record(&paths, "new").is_err());
    assert_eq!(fs::read_to_string(other).unwrap(), "untouched");
}
