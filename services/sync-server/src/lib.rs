pub mod api;
mod backup;
pub mod diary;
mod diary_import;
mod logging;
pub mod processing;
mod request_log;
pub mod store;
pub mod worker;

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub const SNAPSHOT_LIMIT: usize = 64 * 1024 * 1024;
pub const AUDIO_LIMIT: usize = 128 * 1024 * 1024;
pub const TEXT_LIMIT: usize = 4 * 1024 * 1024;
pub const RECORD_LIMIT: usize = 50_000;

#[derive(Debug)]
pub struct Error {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub current: Option<Value>,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            current: None,
        }
    }
    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "INVALID_DATA", message)
    }
    pub fn conflict(code: &'static str, message: &str) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut value = json!({"error":{"code":self.code,"message":self.message,"retryable":self.status==StatusCode::SERVICE_UNAVAILABLE||self.status==StatusCode::TOO_MANY_REQUESTS}});
        if let Some(current) = self.current {
            value["current"] = current;
        }
        (self.status, Json(value)).into_response()
    }
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "STORAGE_UNAVAILABLE",
            "Database operation failed",
        )
    }
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "IO_ERROR",
            "File operation failed",
        )
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::bad("Invalid JSON")
    }
}

#[derive(Clone)]
pub struct Models {
    pub processor_timeout_seconds: u64,
    pub shared_gpu: bool,
    pub asr_url: String,
    pub asr_key: String,
    pub processor_url: String,
    pub processor_key: String,
    pub asr_ca_pem: Option<Vec<u8>>,
}
impl Default for Models {
    fn default() -> Self {
        Self {
            processor_timeout_seconds: 1800,
            shared_gpu: false,
            asr_url: String::new(),
            asr_key: String::new(),
            processor_url: String::new(),
            processor_key: String::new(),
            asr_ca_pem: None,
        }
    }
}
impl Models {
    pub fn asr_enabled(&self) -> bool {
        !self.asr_url.is_empty() && !self.asr_key.is_empty()
    }
    pub fn processor_enabled(&self) -> bool {
        !self.processor_url.is_empty() && !self.processor_key.is_empty()
    }
}

pub struct State {
    pub root: PathBuf,
    pub db: Mutex<Connection>,
    pub models: Option<Models>,
}
pub type Shared = Arc<State>;
impl State {
    pub fn open(root: PathBuf, models: Option<Models>) -> Result<Shared> {
        store::open(root, models)
    }
    pub fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.db.lock().map_err(|_| {
            Error::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "STORAGE_UNAVAILABLE",
                "Database lock unavailable",
            )
        })
    }
}
/// PTS is canonical; a present (even empty) value overrides the legacy name.
pub fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok().or_else(|| {
        name.strip_prefix("PTS_")
            .and_then(|suffix| std::env::var(format!("LTT_{suffix}")).ok())
    })
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
pub fn hash(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}
pub fn uuid(value: &str) -> Result<uuid::Uuid> {
    uuid::Uuid::parse_str(value).map_err(|_| Error::bad("Expected UUID"))
}
pub fn timestamp(value: &str) -> Result<()> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map_err(|_| Error::bad("Expected RFC3339 timestamp"))?;
    Ok(())
}
