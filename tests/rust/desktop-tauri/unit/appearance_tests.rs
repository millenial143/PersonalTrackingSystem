use super::*;

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pts-appearance-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(path.join("themes")).unwrap();
        Self(path)
    }
    fn config(&self, value: &Value) {
        fs::write(self.0.join("appearance.json"), value.to_string()).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn missing_config_preserves_default_and_never_creates_files() {
    let root = Fixture::new();
    assert_eq!(load(&root.0), defaults());
    assert!(!root.0.join("appearance.json").exists());
}

#[test]
fn custom_palette_and_fonts_are_read_without_modifying_source() {
    let root = Fixture::new();
    root.config(&json!({"schema_version":1,"theme":"violet","font_family":" Noto Sans ","monospace_font_family":"JetBrains Mono"}));
    fs::write(root.0.join("themes/violet.json"), r##"{"schema_version":1,"color_scheme":"dark","colors":{"accent":"#AA88FF","overlay":"#00000066"}}"##).unwrap();
    let view = load(&root.0);
    assert!(view["warning"].is_null());
    assert_eq!(view["colors"]["accent"], "#AA88FF");
    assert_eq!(view["color_scheme"], "dark");
    assert_eq!(view["font_family"], "Noto Sans");
    assert_eq!(view["monospace_font_family"], "JetBrains Mono");
    for theme in ["light", "dark", "system"] {
        root.config(&json!({"schema_version":1,"theme":theme}));
        assert_eq!(load(&root.0)["color_scheme"], theme);
    }
}

#[test]
fn malformed_missing_oversized_and_injected_values_fall_back_without_rewrite() {
    let root = Fixture::new();
    for text in [
        "{broken".to_owned(),
        " ".repeat(MAX_FILE_BYTES as usize + 1),
        json!({"schema_version":2}).to_string(),
        json!({"schema_version":1,"theme":"missing"}).to_string(),
        json!({"schema_version":1,"font_family":"\ninvalid"}).to_string(),
        json!({"schema_version":1,"unknown":true}).to_string(),
    ] {
        fs::write(root.0.join("appearance.json"), &text).unwrap();
        let view = load(&root.0);
        assert_eq!(view["theme"], "system");
        assert!(view["warning"].is_string());
        assert_eq!(
            fs::read_to_string(root.0.join("appearance.json")).unwrap(),
            text
        );
    }
    root.config(&json!({"schema_version":1,"theme":"bad"}));
    for colors in [
        json!({"accent":"url(file:///etc/passwd)"}),
        json!({"unknown":"#123456"}),
        json!({"text":"#xyzxyz"}),
    ] {
        fs::write(
            root.0.join("themes/bad.json"),
            json!({"schema_version":1,"color_scheme":"light","colors":colors}).to_string(),
        )
        .unwrap();
        assert!(load(&root.0)["warning"].is_string());
    }
}

#[test]
fn paths_and_symlinks_cannot_select_outside_files() {
    let root = Fixture::new();
    for theme in ["../outside", "/etc/passwd", "other.json", "A", ""] {
        root.config(&json!({"schema_version":1,"theme":theme}));
        assert!(load(&root.0)["warning"].is_string());
    }
    root.config(&json!({"schema_version":1,"theme":"linked"}));
    std::os::unix::fs::symlink(
        root.0.join("appearance.json"),
        root.0.join("themes/linked.json"),
    )
    .unwrap();
    assert!(load(&root.0)["warning"].is_string());
    fs::remove_file(root.0.join("themes/linked.json")).unwrap();
    fs::remove_dir(root.0.join("themes")).unwrap();
    std::os::unix::fs::symlink(&root.0, root.0.join("themes")).unwrap();
    assert!(load(&root.0)["warning"].is_string());
    fs::remove_file(root.0.join("appearance.json")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", root.0.join("appearance.json")).unwrap();
    assert!(load(&root.0)["warning"].is_string());
}
