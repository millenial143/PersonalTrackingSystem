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
#[path = "../../../../tests/rust/desktop-tauri/unit/appearance_tests.rs"]
mod tests;
