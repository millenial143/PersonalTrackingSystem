use crate::{store, store::SyncRequest, *};
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, Response},
    routing::{get, post, put},
};
use futures_util::StreamExt;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

#[derive(Clone)]
struct Device {
    id: String,
}
async fn auth(State(state): State<Shared>, mut req: Request, next: Next) -> Result<Response> {
    let token = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() <= 256)
        .ok_or_else(|| {
            Error::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Valid device key required",
            )
        })?;
    let (id, role) = store::authenticate(&*state.lock()?, token)?;
    let path = req.uri().path();
    if role == "mobile"
        && !(path == "/v1/info" || path == "/v1/projects" || path.starts_with("/v1/recordings/"))
    {
        return Err(Error::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Desktop key required",
        ));
    }
    req.extensions_mut().insert(Device { id });
    Ok(next.run(req).await)
}
pub fn router(state: Shared) -> Router {
    let protected = Router::new()
        .route("/v1/info", get(info))
        .route("/v1/projects", get(projects))
        .route("/v1/snapshot", get(snapshot))
        .route("/v1/sync", post(sync))
        .route("/v1/recordings/{id}", put(upload).get(recording))
        .route("/v1/recordings/{id}/retry", post(retry))
        .route("/v1/diary/files", get(diary_list))
        .route("/v1/diary/files/{id}", get(diary_get).put(diary_put))
        .layer(DefaultBodyLimit::max(SNAPSHOT_LIMIT))
        .layer(middleware::from_fn_with_state(state.clone(), auth));
    Router::new()
        .route(
            "/health",
            get(|| async { Json(json!({"status":"ok","service":"pts-sync"})) }),
        )
        .route("/docs", get(documentation))
        .route("/docs/", get(documentation))
        .route("/openapi.json", get(openapi))
        .merge(protected)
        .layer(middleware::from_fn(crate::request_log::log))
        .with_state(state)
}
async fn documentation() -> Html<&'static str> {
    Html(include_str!("../docs/index.html"))
}
async fn openapi() -> impl axum::response::IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        include_str!("../docs/openapi.json"),
    )
}

async fn info(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::info(&*s.lock()?)?))
}
async fn projects(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::projects(&*s.lock()?)?))
}
async fn snapshot(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::snapshot(&*s.lock()?)?))
}
fn json_error(rejection: axum::extract::rejection::JsonRejection) -> Error {
    if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
        Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "LIMIT_EXCEEDED",
            "JSON request exceeds 64 MiB",
        )
    } else {
        Error::bad("Invalid JSON request")
    }
}

async fn sync(
    State(s): State<Shared>,
    Extension(d): Extension<Device>,
    input: std::result::Result<Json<SyncRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(input) = input.map_err(json_error)?;
    Ok(Json(store::sync(&mut *s.lock()?, &d.id, input)?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadQuery {
    kind: String,
    project_id: Option<String>,
    category: Option<String>,
}
fn header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| Error::bad(format!("Missing {name}")))
}
async fn upload(
    State(s): State<Shared>,
    Path(id): Path<String>,
    query: std::result::Result<Query<UploadQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<Value>)> {
    uuid(&id)?;
    let Query(q) = query.map_err(|_| Error::bad("Invalid recording query"))?;
    if !["task", "diary"].contains(&q.kind.as_str()) || (q.kind == "task") != q.project_id.is_some()
    {
        return Err(Error::bad(
            "Task requires project; diary must not specify project",
        ));
    }
    if q.kind == "diary" && q.category.is_some() {
        return Err(Error::bad("Diary must not specify task category"));
    }
    let category = if q.kind == "task" {
        let category = q.category.as_deref().unwrap_or("active");
        if !["active", "inactive", "idea"].contains(&category) {
            return Err(Error::bad("Invalid task category"));
        }
        Some(category)
    } else {
        None
    };
    if let Some(project) = &q.project_id {
        uuid(project)?;
    }
    if header(&headers, "content-type")? != "audio/mpeg" {
        return Err(Error::bad("Expected audio/mpeg"));
    }
    let sha = header(&headers, "x-audio-sha256")?.to_owned();
    if sha.len() != 64
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::bad("Invalid SHA256"));
    }
    let created = header(&headers, "x-created-at")?.to_owned();
    timestamp(&created)?;
    if headers
        .get("content-length")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        .is_some_and(|n| n > AUDIO_LIMIT)
    {
        return Err(Error::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "TOO_LARGE",
            "Audio exceeds 128 MiB",
        ));
    }
    {
        let db = s.lock()?;
        if store::recording(&db, &id)?.is_none()
            && let Some(project) = &q.project_id
        {
            store::project_available(&db, project)?;
        }
    }
    let temp = s
        .root
        .join("uploads")
        .join(format!("{}.part", Uuid::new_v4()));
    let result=async {
        let mut file=tokio::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temp).await?;
        let mut stream=body.into_data_stream();let mut size=0usize;let mut digest=Sha256::new();
        while let Some(chunk)=stream.next().await {let chunk=chunk.map_err(|_|Error::bad("Incomplete audio upload"))?;size=size.checked_add(chunk.len()).ok_or_else(||Error::bad("Invalid size"))?;if size>AUDIO_LIMIT{return Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE,"TOO_LARGE","Audio exceeds 128 MiB"))}digest.update(&chunk);file.write_all(&chunk).await?;}
        if size==0||format!("{:x}",digest.finalize())!=sha{return Err(Error::bad("Audio hash or size mismatch"))}file.sync_all().await?;drop(file);
        let mut db=s.lock()?;let tx=db.transaction()?;
        if let Some(old)=store::recording(&tx,&id)?{
            if old["kind"]!=q.kind||old["category"]!=json!(category)||old["project_id"]!=json!(q.project_id)||old["created_at"]!=created||old["audio_sha256"]!=sha||old["audio_bytes"]!=json!(size){return Err(Error::conflict("RECORDING_MISMATCH","Recording ID already has different data"))}
            return Ok((StatusCode::OK,Json(json!({"recording":old}))));
        }
        if let Some(project)=&q.project_id{store::project_available(&tx,project)?;}
        let final_path=s.root.join("audio").join(format!("{id}.mp3"));
        if final_path.exists(){if fs::symlink_metadata(&final_path)?.file_type().is_symlink()||hash(&store::safe_read(&final_path,AUDIO_LIMIT)?)!=sha{return Err(Error::conflict("RECORDING_MISMATCH","Stored audio does not match"))}}
        else{fs::rename(&temp,&final_path)?;fs::File::open(final_path.parent().unwrap())?.sync_all()?;}
        let task_id=if q.kind=="task"{Some(Uuid::new_v4().to_string())}else{None};
        tx.execute("INSERT INTO recordings(id,kind,project_id,created_at,audio_sha256,audio_bytes,state,stage,task_id,category) VALUES(?1,?2,?3,?4,?5,?6,'accepted','asr',?7,?8)",params![id,q.kind,q.project_id,created,sha,size as i64,task_id,category.unwrap_or("active")])?;
        let response=store::recording(&tx,&id)?.unwrap();tx.commit()?;Ok((StatusCode::CREATED,Json(json!({"recording":response}))))
    }.await;
    let _ = tokio::fs::remove_file(temp).await;
    result
}
async fn recording(State(s): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    uuid(&id)?;
    let value = store::recording(&*s.lock()?, &id)?.ok_or_else(not_found)?;
    Ok(Json(json!({"recording":value})))
}
fn not_found() -> Error {
    Error::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Record not found")
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryRequest {
    request_id: Uuid,
}
async fn retry(
    State(s): State<Shared>,
    Extension(d): Extension<Device>,
    Path(id): Path<String>,
    input: std::result::Result<Json<RetryRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(input) = input.map_err(json_error)?;
    uuid(&id)?;
    let payload = json!({"id":id,"request_id":input.request_id});
    let mut db = s.lock()?;
    let tx = db.transaction()?;
    if let Some(v) = store::receipt(&tx, &d.id, "retry", &input.request_id, &payload)? {
        return Ok(Json(v));
    }
    let old = store::recording(&tx, &id)?.ok_or_else(not_found)?;
    if old["state"] == "failed" || old["error"]["code"] == "MODE_NOT_SUPPORTED" {
        tx.execute("UPDATE recordings SET state=CASE WHEN stage='asr' THEN 'accepted' ELSE 'transcribed' END,attempts=0,next_attempt=0,error=NULL,blocked_protocol=NULL WHERE id=?1",[&id])?;
    }
    let response = json!({"recording":store::recording(&tx,&id)?});
    store::save_receipt(&tx, &d.id, "retry", &input.request_id, &payload, &response)?;
    tx.commit()?;
    Ok(Json(response))
}
async fn diary_list(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::diary_list(&*s.lock()?)?))
}
async fn diary_get(State(s): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    uuid(&id)?;
    let value = store::diary_file(&*s.lock()?, &id)?.ok_or_else(not_found)?;
    if let Some(text) = value["text"].as_str() {
        let path = s.root.join("diary").join(format!("{id}.md"));
        if store::safe_read(&path, TEXT_LIMIT).ok().as_deref() != Some(text.as_bytes()) {
            store::atomic_file(&path, text.as_bytes())?
        }
    }
    Ok(Json(value))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileChange {
    request_id: Uuid,
    base_revision: u64,
    name: String,
    text: Option<String>,
    deleted: bool,
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 180
        && name.ends_with(".md")
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
}
async fn diary_put(
    State(s): State<Shared>,
    Extension(d): Extension<Device>,
    Path(id): Path<String>,
    input: std::result::Result<Json<FileChange>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(input) = input.map_err(json_error)?;
    uuid(&id)?;
    if !valid_name(&input.name)
        || input.deleted != input.text.is_none()
        || input
            .text
            .as_ref()
            .is_some_and(|s| s.len() > TEXT_LIMIT || !store::file_identity(s, &id))
    {
        return Err(Error::bad("Invalid Markdown update"));
    }
    let payload = json!({"id":id,"change":input});
    let mut db = s.lock()?;
    let tx = db.transaction()?;
    if let Some(v) = store::receipt(&tx, &d.id, "diary", &input.request_id, &payload)? {
        return Ok(Json(v));
    }
    let old = store::diary_file(&tx, &id)?.ok_or_else(not_found)?;
    if old["file"]["revision"] != input.base_revision {
        let mut e = Error::conflict("FILE_CONFLICT", "File changed on server");
        e.current = Some(old);
        return Err(e);
    }
    let collision: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM diary_files WHERE name=?1 AND id<>?2 AND deleted=0)",
        params![input.name, id],
        |r| r.get(0),
    )?;
    if !input.deleted && collision {
        return Err(Error::conflict(
            "NAME_CONFLICT",
            "Another file has that name",
        ));
    }
    let text = match &input.text {
        Some(v) => v.clone(),
        None => tx.query_row("SELECT text FROM diary_files WHERE id=?1", [&id], |r| {
            r.get::<_, String>(0)
        })?,
    };
    let rev = input
        .base_revision
        .checked_add(1)
        .filter(|n| *n <= i64::MAX as u64)
        .ok_or_else(|| Error::bad("Invalid revision"))?;
    store::atomic_file(
        &s.root.join("diary").join(format!("{id}.md")),
        text.as_bytes(),
    )?;
    tx.execute(
        "UPDATE diary_files SET name=?1,revision=?2,text=?3,deleted=?4,updated_at=?5 WHERE id=?6",
        params![input.name, rev as i64, text, input.deleted, now(), id],
    )?;
    tx.execute(
        "INSERT INTO diary_versions VALUES(?1,?2,?3,?4,?5)",
        params![id, rev as i64, text, input.name, input.deleted],
    )?;
    let response = store::diary_file(&tx, &id)?.unwrap();
    store::save_receipt(&tx, &d.id, "diary", &input.request_id, &payload, &response)?;
    tx.commit()?;
    Ok(Json(response))
}
