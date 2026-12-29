use super::{ApiError, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

pub const DEFAULT_TEMPLATE: &str = include_str!("instruction_defaults.md");
pub const MAX_TEXT: usize = 64 * 1024;
pub const MAX_BOOK: usize = 400 * 1024;
const BUILTINS: [(&str, &str, usize); 4] = [
    ("tracker-v1", "Работа с задачами в PTS", 2),
    ("workflow-v1", "Порядок работы и итог задачи", 2),
    ("revisions-v1", "Проверка версий и границы доступа", 1),
    ("categories-v1", "Неактивные задачи и идеи", 2),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuiltinInstruction {
    pub id: String,
    pub title: String,
    pub text: String,
}

pub fn builtins() -> Vec<BuiltinInstruction> {
    let mut paragraphs = DEFAULT_TEMPLATE.split("\n\n");
    BUILTINS
        .into_iter()
        .map(|(id, title, count)| BuiltinInstruction {
            id: id.into(),
            title: title.into(),
            text: paragraphs
                .by_ref()
                .take(count)
                .collect::<Vec<_>>()
                .join("\n\n"),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstructionModule {
    Builtin {
        id: String,
        enabled: bool,
    },
    Custom {
        id: Uuid,
        enabled: bool,
        title: String,
        text: String,
    },
    Legacy {
        id: String,
        enabled: bool,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstructionBook {
    pub modules: Vec<InstructionModule>,
}

impl InstructionBook {
    pub fn from_legacy(text: Option<String>) -> Self {
        let enabled = text.is_none();
        let mut modules = BUILTINS
            .iter()
            .map(|(id, _, _)| InstructionModule::Builtin {
                id: (*id).into(),
                enabled,
            })
            .collect::<Vec<_>>();
        if let Some(text) = text {
            modules.push(InstructionModule::Legacy {
                id: "legacy".into(),
                enabled: true,
                text,
            });
        }
        Self { modules }
    }

    pub fn legacy(&self) -> Option<&str> {
        self.modules.iter().find_map(|module| match module {
            InstructionModule::Legacy { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn validate(&self) -> Result<()> {
        if self.modules.len() > 64
            || serde_json::to_vec(self).expect("serializable book").len() > MAX_BOOK
        {
            return Err(ApiError::field(
                "book",
                "Книга превышает размер 400 KiB или содержит более 64 модулей",
            ));
        }
        let mut builtin_ids = BTreeSet::new();
        let mut custom_ids = BTreeSet::new();
        let mut legacy = false;
        for module in &self.modules {
            let valid = match module {
                InstructionModule::Builtin { id, .. } => {
                    BUILTINS.iter().any(|(known, _, _)| *known == id) && builtin_ids.insert(id)
                }
                InstructionModule::Custom {
                    id, title, text, ..
                } => {
                    !id.is_nil()
                        && custom_ids.insert(id)
                        && !title.trim().is_empty()
                        && title.chars().count() <= 120
                        && !text.trim().is_empty()
                        && safe_text(text)
                }
                InstructionModule::Legacy { id, text, .. } => {
                    let valid = id == "legacy" && !legacy && text.len() <= MAX_TEXT;
                    legacy = true;
                    valid
                }
            };
            if !valid {
                return Err(ApiError::field(
                    "book",
                    "Некорректный или повторяющийся модуль инструкций",
                ));
            }
        }
        if builtin_ids.len() != BUILTINS.len() {
            return Err(ApiError::field(
                "book",
                "В книге должны присутствовать все встроенные модули",
            ));
        }
        Ok(())
    }

    pub fn render(&self) -> Result<String> {
        self.validate()?;
        let definitions = builtins();
        let mut parts = Vec::new();
        for module in &self.modules {
            match module {
                InstructionModule::Builtin { id, enabled: true } => {
                    let definition = definitions
                        .iter()
                        .find(|module| module.id == *id)
                        .expect("validated module");
                    parts.push(definition.text.as_str());
                }
                InstructionModule::Custom {
                    text,
                    enabled: true,
                    ..
                }
                | InstructionModule::Legacy {
                    text,
                    enabled: true,
                    ..
                } => {
                    if text.trim().is_empty() {
                        return Err(ApiError::field(
                            "book",
                            "Уберите пустой старый текст из выбранных модулей",
                        ));
                    }
                    parts.push(text.as_str());
                }
                _ => {}
            }
        }
        let rendered = parts.join("\n\n");
        if !safe_text(&rendered) {
            return Err(ApiError::field(
                "book",
                "Выбранные инструкции превышают 64 KiB или содержат служебные маркеры",
            ));
        }
        Ok(rendered)
    }
}

fn safe_text(text: &str) -> bool {
    text.len() <= MAX_TEXT
        && ![
            "<!-- pts:instructions ",
            "<!-- /pts:instructions -->",
            "<!-- ltt:instructions ",
            "<!-- /ltt:instructions -->",
        ]
        .iter()
        .any(|marker| text.contains(marker))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstructionMode {
    Inherit,
    Own,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "scope", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstructionValue {
    Global {
        book: InstructionBook,
    },
    Project {
        mode: InstructionMode,
        own: Option<InstructionBook>,
        protected: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InstructionFormat {
    #[serde(rename = "modules/1")]
    ModulesV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TemplateRecord {
    Legacy {
        text: String,
    },
    Structured {
        format: InstructionFormat,
        value: InstructionValue,
    },
}

pub fn validate_for_scope(scope: &str, record: &TemplateRecord) -> Result<()> {
    let is_global = scope == "global";
    if !is_global && Uuid::parse_str(scope).is_err() {
        return Err(ApiError::field("scope", "Некорректная область инструкций"));
    }
    match record {
        TemplateRecord::Legacy { text } if text.len() <= MAX_TEXT => Ok(()),
        TemplateRecord::Structured {
            value: InstructionValue::Global { book },
            ..
        } if is_global => book.validate(),
        TemplateRecord::Structured {
            value: InstructionValue::Project { mode, own, .. },
            ..
        } if !is_global && (*mode == InstructionMode::Inherit || own.is_some()) => {
            if let Some(book) = own {
                book.validate()?;
            }
            Ok(())
        }
        _ => Err(ApiError::field(
            "scope",
            "Инструкции не соответствуют области или превышают лимит",
        )),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = super::require_fields)]
pub struct GlobalInstructionBook {
    pub etag: String,
    pub book: InstructionBook,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = super::require_fields)]
pub struct InstructionSettingsV2 {
    pub project_id: Option<Uuid>,
    pub etag: String,
    pub value: InstructionValue,
    pub global: Option<GlobalInstructionBook>,
    pub builtins: Vec<BuiltinInstruction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveInstructionsV2 {
    pub project_id: Option<Uuid>,
    pub value: InstructionValue,
    pub expected_etag: String,
    pub source_global_etag: Option<String>,
    pub request_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewInstructionsV2 {
    pub book: InstructionBook,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = super::require_fields)]
pub struct InstructionPreview {
    pub text: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstructionIntent {
    Direct,
    Bulk { global_etag: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectInstructionsV2 {
    pub project_id: Uuid,
    pub intent: InstructionIntent,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = super::require_fields)]
pub struct InstructionTicket {
    pub project_id: Uuid,
    pub intent: InstructionIntent,
    pub template_etag: String,
    pub file_etag: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstructionInspectionStatus {
    Missing,
    Current,
    Outdated,
    Conflict,
    Unavailable,
    ReadOnly,
    Excluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstructionAction {
    Write,
    Clear,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = super::require_fields)]
pub struct InstructionInspection {
    pub project_id: Uuid,
    pub path: String,
    pub status: InstructionInspectionStatus,
    pub message: String,
    pub protected: bool,
    pub action: InstructionAction,
    pub ticket: Option<InstructionTicket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishInstructionsV2 {
    pub ticket: InstructionTicket,
    pub request_id: Uuid,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn golden_default_matches_the_original_bytes() {
        assert_eq!(
            InstructionBook::from_legacy(None).render().unwrap(),
            DEFAULT_TEMPLATE
        );
        assert!(DEFAULT_TEMPLATE.ends_with('\n'));
        assert!(DEFAULT_TEMPLATE.contains("pts.idea"));
        assert!(DEFAULT_TEMPLATE.contains("pts_get_task"));
    }

    #[test]
    fn legacy_bytes_survive_roundtrip_and_active_invalid_text_is_declined() {
        let text = "\r\n# Owner text\r\n\r\n  ";
        let book = InstructionBook::from_legacy(Some(text.into()));
        assert_eq!(book.render().unwrap(), text);
        let invalid = InstructionBook::from_legacy(Some("<!-- /pts:instructions -->".into()));
        invalid.validate().unwrap();
        assert!(invalid.render().is_err());
    }

    #[test]
    fn book_order_and_selection_are_used_without_discarding_body() {
        let mut book = InstructionBook::from_legacy(Some("Original".into()));
        book.modules[4] = InstructionModule::Legacy {
            id: "legacy".into(),
            enabled: false,
            text: "Original".into(),
        };
        assert_eq!(book.render().unwrap(), "");
        for text in ["Second", "First"] {
            book.modules.insert(
                0,
                InstructionModule::Custom {
                    id: Uuid::new_v4(),
                    enabled: true,
                    title: text.into(),
                    text: text.into(),
                },
            );
        }
        assert_eq!(book.render().unwrap(), "First\n\nSecond");
        assert_eq!(book.legacy(), Some("Original"));
    }
}
