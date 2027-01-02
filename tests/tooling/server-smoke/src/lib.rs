//! Isolated toolchain fixture. Not a production sync server.
#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        routing::get,
    };
    use serde_json::{Value, json};

    async fn projects(headers: HeaderMap) -> Result<Json<Value>, StatusCode> {
        if headers.get("authorization").and_then(|v| v.to_str().ok())
            != Some("Bearer smoke-test-only")
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(Json(json!({"projects": [], "fixture": true})))
    }

    #[tokio::test]
    async fn axum_and_rustls_client_serve_http_with_access_checks() {
        let app = Router::new()
            .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
            .route("/v1/projects", get(projects));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let health: Value = client
            .get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["status"], "ok");
        assert_eq!(
            client
                .get(format!("{base}/v1/projects"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let projects: Value = client
            .get(format!("{base}/v1/projects"))
            .bearer_auth("smoke-test-only")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(projects["projects"], json!([]));
        assert_eq!(projects["fixture"], true);
        server.abort();
        let _ = server.await;
    }
}
