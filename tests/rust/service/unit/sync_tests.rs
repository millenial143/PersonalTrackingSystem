use super::*;
use std::os::unix::fs::PermissionsExt;
#[test]
fn settings_enforce_tls_and_never_expose_tokens() {
    let mut settings = Settings {
        origin: "http://example.org:8080".into(),
        token: "private-key".into(),
        allow_loopback_http: true,
        ..Default::default()
    };
    assert!(validate(&mut settings).is_err());
    settings.origin = "https://user:password@example.org".into();
    assert!(validate(&mut settings).is_err());
    settings.origin = "https://example.org/path".into();
    assert!(validate(&mut settings).is_err());
    settings.origin = "https://example.org:443".into();
    validate(&mut settings).unwrap();
    assert!(
        !serde_json::to_string(&exposed(&settings))
            .unwrap()
            .contains("private-key")
    );
    settings.origin = "http://127.0.0.1:8080".into();
    validate(&mut settings).unwrap();
    settings.allow_loopback_http = false;
    assert!(validate(&mut settings).is_err());
}
#[test]
fn private_settings_keep_key_on_blank_update_and_reject_stale_database() {
    let dir = tempfile::tempdir().unwrap();
    let store = pts_storage::Store::new(dir.path()).unwrap();
    let info = store.request("database.get", json!({})).unwrap();
    let context = info["context"].as_str().unwrap();
    let params =
        json!({"origin":"https://example.org","token":"private-key","ca_pem":"","diary_folder":""});
    let result = request(dir.path(), context, "save", params).unwrap();
    assert_eq!(result["has_token"], true);
    assert!(result.get("token").is_none());
    request(
        dir.path(),
        context,
        "save",
        json!({"origin":"https://example.org","token":""}),
    )
    .unwrap();
    assert_eq!(load(dir.path()).unwrap().token, "private-key");
    assert_eq!(
        fs::metadata(dir.path().join("sync-settings.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
    assert!(request(dir.path(), "stale", "get", json!({})).is_err());
}
