use super::*;
use pts_domain::instruction_modules::{TemplateRecord, validate_for_scope};

const FLOOR: &str = "requires_instruction_modules";

pub(super) fn required(conn: &Connection) -> Result<bool> {
    Ok(meta(conn, FLOOR)?.is_some())
}

pub(super) fn deserialize_floor<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<bool>, D::Error> {
    bool::deserialize(input).map(Some)
}

pub(super) fn check_capability(compatible: bool, required: bool) -> Result<()> {
    if !compatible && required {
        return Err(Error::conflict(
            "INSTRUCTION_MODULES_UPGRADE_REQUIRED",
            "Update the desktop client to synchronize instruction modules",
        ));
    }
    Ok(())
}

pub(super) fn activate(conn: &Connection, requested: bool) -> Result<()> {
    if requested {
        conn.execute("INSERT OR IGNORE INTO meta VALUES(?1,'1')", [FLOOR])?;
    }
    Ok(())
}

pub(super) fn validate(change: &Change) -> Result<()> {
    let record: TemplateRecord = serde_json::from_value(change.value.clone())
        .map_err(|_| Error::bad("Invalid instruction template"))?;
    validate_for_scope(&change.id, &record).map_err(|_| Error::bad("Invalid instruction template"))
}

fn is_structured(value: &Value) -> bool {
    value["format"] == "modules/1"
}

pub(super) fn validate_floor(input: &SyncRequest) -> Result<()> {
    if input.requires_instruction_modules != Some(true)
        && input
            .changes
            .iter()
            .any(|change| change.kind == "template" && is_structured(&change.value))
    {
        return Err(Error::bad("Instruction modules require a feature floor"));
    }
    Ok(())
}

pub(super) fn is_downgrade(change: &Change, old: Option<&Record>) -> bool {
    change.kind == "template"
        && change.value["text"].is_string()
        && old.is_some_and(|record| is_structured(&record.value))
}
