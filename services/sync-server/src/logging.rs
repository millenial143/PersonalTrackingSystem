use serde::Serialize;
use serde_json::{Map, Value};
use std::io::Write;

#[derive(Serialize)]
struct Entry {
    timestamp: String,
    level: String,
    service: &'static str,
    event: String,
    message: String,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

fn take_text(fields: &mut Map<String, Value>, key: &str) -> Option<String> {
    fields.remove(key)?.as_str().map(str::to_owned)
}

fn entry(value: Value) -> Option<Entry> {
    let Value::Object(mut fields) = value else {
        return None;
    };
    for key in [
        "service",
        "request_id",
        "client_request_id",
        "gateway_request_id",
        "recovery_request_id",
    ] {
        fields.remove(key);
    }
    let event = take_text(&mut fields, "event")?;
    let level = take_text(&mut fields, "level").unwrap_or_else(|| {
        let outcome = fields.get("outcome").and_then(Value::as_str);
        let status = fields.get("status").and_then(Value::as_u64);
        if outcome == Some("cancelled") || status == Some(499) || event.ends_with("_cancelled") {
            "warning"
        } else if outcome == Some("error")
            || status.is_some_and(|s| s >= 400)
            || fields.get("error_code").is_some_and(|code| !code.is_null())
            || event.ends_with("_failed")
            || event.ends_with("_error")
        {
            "error"
        } else {
            "info"
        }
        .into()
    });
    let timestamp = take_text(&mut fields, "timestamp").unwrap_or_else(crate::now);
    let message = take_text(&mut fields, "message").unwrap_or_else(|| {
        event
            .replace('_', " ")
            .replace("http ", "HTTP ")
            .replace("gpu ", "GPU ")
    });
    Some(Entry {
        timestamp,
        level,
        service: "sync",
        event,
        message,
        fields,
    })
}

pub(super) fn write(value: Value) {
    if let Some(record) = entry(value)
        && let Ok(line) = serde_json::to_string(&record)
    {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn operator_log_starts_with_readable_metadata_without_request_ids() {
        let record = entry(json!({
            "event": "http_request_finished", "status": 503, "recording_id": "recording", "service": "legacy",
            "request_id": "internal", "client_request_id": "client",
            "gateway_request_id": "gateway", "recovery_request_id": "recovery"
        })).unwrap();
        let line = serde_json::to_string(&record).unwrap();
        assert!(line.starts_with("{\"timestamp\":"));
        assert_eq!(line.matches("\"service\":").count(), 1);
        assert!(!line.contains('\n'));
        let event: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(event["level"], "error");
        assert_eq!(event["service"], "sync");
        assert_eq!(event["message"], "HTTP request finished");
        assert_eq!(event["recording_id"], "recording");
        assert!(
            !event
                .as_object()
                .unwrap()
                .keys()
                .any(|key| key.ends_with("request_id"))
        );
        assert!(event["timestamp"].as_str().unwrap().ends_with('Z'));
    }
}
