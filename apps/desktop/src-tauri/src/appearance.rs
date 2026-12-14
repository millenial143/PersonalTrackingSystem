//! Read-only appearance configuration, scoped to the active data directory.
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

const MAX_FILE_BYTES: u64 = 32 * 1024;
const COLORS: &[&str] = &[
    "background",
    "surface",
    "text",
    "muted",
    "line",
    "accent",
    "accent-text",
    "soft",
    "focus",
    "danger",
    "danger-bg",
    "success",
    "overlay",
    "shadow",
];

fn read_json(path: &Path) -> Result<Value, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_FILE_BYTES {
        return Err("Ожидается обычный JSON-файл не более 32 КиБ".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("Файл больше 32 КиБ".into());
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("Некорректный JSON: {error}"))
}

fn fields(value: &Value, allowed: &[&str]) -> Result<(), String> {
    let object = value.as_object().ok_or("Ожидается JSON-объект")?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("Неизвестное поле: {key}"));
    }
    if value["schema_version"] != 1 {
        return Err("schema_version должен быть 1".into());
    }
    Ok(())
}

fn font(value: &Value, key: &str) -> Result<Value, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(Value::String(name))
            if !name.trim().is_empty()
                && name.chars().count() <= 100
                && !name.chars().any(char::is_control) =>
        {
            Ok(Value::String(name.trim().to_owned()))
        }
        _ => Err(format!(
            "{key}: укажите имя установленного шрифта (1–100 символов)"
        )),
    }
}

fn slug(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}

fn load_checked(root: &Path) -> Result<Value, String> {
    let config = match fs::symlink_metadata(root.join("appearance.json")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(defaults()),
        _ => read_json(&root.join("appearance.json"))?,
    };
    fields(
        &config,
        &[
            "schema_version",
            "theme",
            "font_family",
            "monospace_font_family",
        ],
    )?;
    let theme = match config.get("theme") {
        None => "system",
        Some(Value::String(theme)) => theme,
        _ => return Err("theme должен быть строкой".into()),
    };
    let mut result = defaults();
    result["font_family"] = font(&config, "font_family")?;
    result["monospace_font_family"] = font(&config, "monospace_font_family")?;
    result["theme"] = json!(theme);
    if matches!(theme, "system" | "light" | "dark") {
        result["color_scheme"] = json!(theme);
        return Ok(result);
    }
    if !slug(theme) {
        return Err("Имя темы: 1–64 символа a-z, 0-9, - и _; без пути и расширения".into());
    }
    let themes = root.join("themes");
    let metadata = fs::symlink_metadata(&themes).map_err(|error| error.to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("themes должна быть обычной папкой внутри хранилища".into());
    }
    let palette = read_json(&themes.join(format!("{theme}.json")))?;
    fields(&palette, &["schema_version", "color_scheme", "colors"])?;
    if !matches!(palette["color_scheme"].as_str(), Some("light" | "dark")) {
        return Err("color_scheme темы должен быть light или dark".into());
    }
    let colors = palette["colors"]
        .as_object()
        .ok_or("colors должен быть объектом")?;
    for (key, value) in colors {
        let valid_hex = value.as_str().is_some_and(|color| {
            matches!(color.len(), 7 | 9)
                && color.starts_with('#')
                && color[1..].bytes().all(|c| c.is_ascii_hexdigit())
        });
        if !COLORS.contains(&key.as_str()) || !valid_hex {
            return Err(format!(
                "colors.{key}: допустимы только известные цвета в #RRGGBB или #RRGGBBAA"
            ));
        }
    }
    result["color_scheme"] = palette["color_scheme"].clone();
    result["colors"] = palette["colors"].clone();
    Ok(result)
}

fn defaults() -> Value {
    json!({"theme":"system", "color_scheme":"system", "colors":{}, "font_family":null, "monospace_font_family":null, "warning":null})
}

pub fn load(root: &Path) -> Value {
    load_checked(root).unwrap_or_else(|error| {
        let warning = format!("Не удалось загрузить оформление из {}: {error}. Используется системная тема. Исправьте файл и вернитесь в окно приложения.", root.join("appearance.json").display());
        eprintln!("{warning}");
        let mut fallback = defaults();
        fallback["warning"] = json!(warning);
        fallback
    })
}

#[cfg(test)]
mod tests {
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
}
