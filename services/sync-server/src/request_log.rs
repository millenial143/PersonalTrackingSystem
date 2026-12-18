//! Access events contain only allowlisted metadata, never request/response data.
use axum::{
    extract::{MatchedPath, Request},
    http::{Method, StatusCode},
    middleware::Next,
    response::Response,
};
use serde_json::{Value, json};
use std::{io::Write, time::Instant};
use uuid::Uuid;

fn emit(event: Value) {
    // A closed logging destination must not turn a response or cancellation into
    // a panic. The container runtime handles persistence/rotation of stderr.
    let _ = writeln!(std::io::stderr().lock(), "{event}");
}

fn safe_method(method: &Method) -> &'static str {
    match method.as_str() {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        "TRACE" => "TRACE",
        "CONNECT" => "CONNECT",
        _ => "OTHER",
    }
}

struct RequestLog {
    id: Uuid,
    method: &'static str,
    route: String,
    recording_id: Option<Uuid>,
    started: Instant,
    finished: bool,
    sink: fn(Value),
}

impl RequestLog {
    fn new(request: &Request) -> Self {
        let route = request
            .extensions()
            .get::<MatchedPath>()
            .map(MatchedPath::as_str)
            .unwrap_or("unmatched");
        let recording_id = if matches!(
            route,
            "/v1/recordings/{id}" | "/v1/recordings/{id}/retry" | "/v1/recordings/{id}/reprocess"
        ) {
            request
                .uri()
                .path()
                .strip_prefix("/v1/recordings/")
                .and_then(|path| path.split('/').next())
                .and_then(|id| Uuid::parse_str(id).ok())
        } else {
            None
        };
        Self::with_sink(safe_method(request.method()), route, recording_id, emit)
    }

    fn with_sink(
        method: &'static str,
        route: &str,
        recording_id: Option<Uuid>,
        sink: fn(Value),
    ) -> Self {
        let log = Self {
            id: Uuid::new_v4(),
            method,
            route: route.to_owned(),
            recording_id,
            started: Instant::now(),
            finished: false,
            sink,
        };
        (log.sink)(log.event("http_request_started"));
        log
    }

    fn event(&self, name: &str) -> Value {
        let mut event = json!({
            "timestamp": crate::now(),
            "event": name,
            "direction": "incoming",
            "request_id": self.id,
            "method": self.method,
            "route": self.route,
        });
        if let Some(recording_id) = self.recording_id {
            event["recording_id"] = json!(recording_id);
        }
        event
    }

    fn complete(&mut self, status: Option<StatusCode>) {
        self.finished = true;
        let mut event = self.event("http_request_finished");
        event["duration_ms"] =
            json!(self.started.elapsed().as_millis().min(u64::MAX as u128) as u64);
        event["status"] = json!(status.map(|status| status.as_u16()));
        event["outcome"] = json!(match status {
            Some(status) if status.as_u16() < 400 => "success",
            Some(_) => "error",
            None => "cancelled",
        });
        (self.sink)(event);
    }

    fn finish(mut self, status: StatusCode) {
        self.complete(Some(status));
    }
}

impl Drop for RequestLog {
    fn drop(&mut self) {
        if !self.finished {
            self.complete(None);
        }
    }
}

pub(crate) async fn log(request: Request, next: Next) -> Response {
    let log = RequestLog::new(&request);
    let response = next.run(request).await;
    log.finish(response.status());
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use std::cell::RefCell;

    thread_local! {
        static EVENTS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    }

    fn capture(event: Value) {
        EVENTS.with(|events| events.borrow_mut().push(event));
    }

    fn events() -> Vec<Value> {
        EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
    }

    #[test]
    fn finished_events_correlate_status_duration_and_recording_without_double_finish() {
        for (status, outcome) in [
            (StatusCode::OK, "success"),
            (StatusCode::UNAUTHORIZED, "error"),
        ] {
            let recording_id = Uuid::new_v4();
            let log =
                RequestLog::with_sink("PUT", "/v1/recordings/{id}", Some(recording_id), capture);
            log.finish(status);
            let events = events();
            assert_eq!(events.len(), 2);
            assert_eq!(events[0]["event"], "http_request_started");
            assert_eq!(events[1]["event"], "http_request_finished");
            assert_eq!(events[0]["request_id"], events[1]["request_id"]);
            Uuid::parse_str(events[0]["request_id"].as_str().unwrap()).unwrap();
            chrono::DateTime::parse_from_rfc3339(events[0]["timestamp"].as_str().unwrap()).unwrap();
            assert_eq!(events[1]["status"], status.as_u16());
            assert_eq!(events[1]["outcome"], outcome);
            assert_eq!(events[1]["recording_id"], recording_id.to_string());
            assert!(events[1]["duration_ms"].as_u64().is_some());
        }
    }

    #[test]
    fn dropping_unfinished_request_reports_cancelled() {
        drop(RequestLog::with_sink("GET", "/health", None, capture));
        let events = events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1]["outcome"], "cancelled");
        assert!(events[1]["status"].is_null());
    }

    #[test]
    fn request_metadata_never_uses_uri_query_headers_body_or_unknown_method() {
        let request = Request::builder()
            .method("SECRET_METHOD")
            .uri("/private-secret-path?token=query-secret")
            .header("authorization", "Bearer header-secret")
            .body(Body::from("audio and transcript secret"))
            .unwrap();
        let log = RequestLog::new(&request);
        let event = log.event("http_request_started");
        assert_eq!(event["method"], "OTHER");
        assert_eq!(event["route"], "unmatched");
        assert!(event.get("recording_id").is_none());
        for secret in [
            "SECRET_METHOD",
            "private-secret-path",
            "query-secret",
            "header-secret",
            "transcript secret",
        ] {
            assert!(!event.to_string().contains(secret));
        }
    }
}
