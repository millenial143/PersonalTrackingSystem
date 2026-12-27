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
        && !(path == "/v1/diary/types"
            || path == "/v1/info"
            || path == "/v1/projects"
            || (path.starts_with("/v1/recordings/") && !path.ends_with("/reprocess")))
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
        .route(
            "/v1/backup",
            get(crate::backup::download).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route("/v1/sync", post(sync))
        .route("/v1/recordings/{id}", put(upload).get(recording))
        .route("/v1/recordings/{id}/retry", post(retry))
        .route("/v1/recordings/{id}/reprocess", post(reprocess))
        .route(
            "/v1/processing/config",
            get(processing_config).put(processing_put),
        )
        .route("/v1/diary/types", get(diary_types))
        .route("/v1/diary/import-transcripts", post(import_transcripts))
        .route("/v1/diary/assets", get(assets_list))
        .route("/v1/diary/assets/{id}", get(asset_get).put(asset_put))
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

async fn import_transcripts(
    State(state): State<Shared>,
    Extension(device): Extension<Device>,
    input: std::result::Result<Json<crate::diary_import::ImportRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(input) = input.map_err(json_error)?;
    let response = tokio::task::spawn_blocking(move || crate::diary_import::import(&state, &device.id, input))
        .await
        .map_err(|_| Error::new(StatusCode::SERVICE_UNAVAILABLE, "IMPORT_UNAVAILABLE", "Transcript import interrupted"))??;
    Ok(Json(response))
}

async fn info(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::info(&*s.lock()?)?))
}
async fn projects(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::projects(&*s.lock()?)?))
}
#[derive(Deserialize)]
struct SnapshotQuery {
    after_move_seq: Option<u64>,
}

fn sync_capabilities(headers: &HeaderMap) -> store::ClientCapabilities {
    let accepts = |name| headers.get(name).is_some_and(|value| value == "1");
    store::ClientCapabilities {
        recurrence: accepts("x-pts-recurrence-fence"),
        task_move: accepts("x-pts-task-move"),
        instruction_modules: accepts("x-pts-instruction-modules"),
    }
}

async fn snapshot(
    State(s): State<Shared>,
    headers: HeaderMap,
    Query(query): Query<SnapshotQuery>,
) -> Result<Json<Value>> {
    Ok(Json(store::client_snapshot(
        &mut *s.lock()?,
        sync_capabilities(&headers),
        query.after_move_seq,
    )?))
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
    headers: HeaderMap,
    input: std::result::Result<Json<SyncRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>> {
    let Json(input) = input.map_err(json_error)?;
    Ok(Json(store::client_sync(
        &mut *s.lock()?,
        &d.id,
        input,
        sync_capabilities(&headers),
    )?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadQuery {
    kind: String,
    project_id: Option<String>,
    category: Option<String>,
    diary_type: Option<String>,
    diary_date: Option<String>,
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
    if q.kind == "task" && (q.diary_type.is_some() || q.diary_date.is_some()) {
        return Err(Error::bad("Task must not specify diary metadata"));
    }
    if let Some(date) = &q.diary_date {
        if date.len() != 10 || chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
            return Err(Error::bad("Invalid diary date"));
        }
    }
    let diary_type = if q.kind == "diary" {
        Some(q.diary_type.as_deref().unwrap_or("diary"))
    } else {
        None
    };
    {
        let db = s.lock()?;
        if q.kind == "diary"
            && store::recording(&db, &id)?.is_none()
            && !crate::diary::config(&db)?
                .diary_types
                .iter()
                .any(|t| Some(t.id.as_str()) == diary_type && t.enabled)
        {
            return Err(Error::bad("Diary type is disabled or unknown"));
        }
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
            if old["diary_type"]!=json!(diary_type)||old["diary_date"]!=json!(q.diary_date)||old["kind"]!=q.kind||old["category"]!=json!(category)||old["project_id"]!=json!(q.project_id)||old["created_at"]!=created||old["audio_sha256"]!=sha||old["audio_bytes"]!=json!(size){return Err(Error::conflict("RECORDING_MISMATCH","Recording ID already has different data"))}
            return Ok((StatusCode::OK,Json(json!({"recording":old}))));
        }
        if let Some(project)=&q.project_id{store::project_available(&tx,project)?;}
        let final_path=s.root.join("audio").join(format!("{id}.mp3"));
        if final_path.exists(){if fs::symlink_metadata(&final_path)?.file_type().is_symlink()||hash(&store::safe_read(&final_path,AUDIO_LIMIT)?)!=sha{return Err(Error::conflict("RECORDING_MISMATCH","Stored audio does not match"))}}
        else{fs::rename(&temp,&final_path)?;fs::File::open(final_path.parent().unwrap())?.sync_all()?;}
        let task_id=if q.kind=="task"{Some(Uuid::new_v4().to_string())}else{None};
        tx.execute("INSERT INTO recordings(id,kind,project_id,created_at,audio_sha256,audio_bytes,state,stage,task_id,category) VALUES(?1,?2,?3,?4,?5,?6,'accepted','asr',?7,?8)",params![id,q.kind,q.project_id,created,sha,size as i64,task_id,category.unwrap_or("active")])?;
        tx.execute("UPDATE recordings SET diary_type=?1,diary_date=?2,queue_order=(SELECT COALESCE(MAX(queue_order),0)+1 FROM recordings) WHERE id=?3",params![diary_type,q.diary_date,id])?;
        if q.kind=="diary"{crate::diary::source_in_tx(&s,&tx,&id,"Recordings","mp3",&store::safe_read(&final_path,AUDIO_LIMIT)?)?;}
        let response=store::recording(&tx,&id)?.unwrap();tx.commit()?;drop(db);crate::diary::reconcile(&s)?;Ok((StatusCode::CREATED,Json(json!({"recording":response}))))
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
/// Queue the retained transcript without touching audio, old results or note bytes.
async fn reprocess(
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
    if let Some(value) = store::receipt(&tx, &d.id, "diary_reprocess", &input.request_id, &payload)?
    {
        return Ok(Json(value));
    }
    let old = store::recording(&tx, &id)?.ok_or_else(not_found)?;
    if old["kind"] != "diary"
        || old["transcript"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(Error::bad(
            "A diary recording with a saved transcript is required",
        ));
    }
    let pending: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM diary_reprocess WHERE recording_id=?1)",
        [&id],
        |r| r.get(0),
    )?;
    if pending || matches!(old["state"].as_str(), Some("processing" | "transcribing")) {
        return Err(Error::conflict(
            "RECORDING_BUSY",
            "Recording is already being processed",
        ));
    }
    tx.execute(
        "INSERT INTO diary_reprocess VALUES(?1,?2)",
        params![id, input.request_id.to_string()],
    )?;
    tx.execute("UPDATE recordings SET state='transcribed',stage='llm',attempts=0,next_attempt=0,error=NULL,blocked_protocol=NULL,queue_order=(SELECT COALESCE(MAX(queue_order),0)+1 FROM recordings) WHERE id=?1", [&id])?;
    tx.execute(
        "UPDATE processing_batch SET closed=1 WHERE recording_id=?1",
        [&id],
    )?;
    let response = json!({"recording":store::recording(&tx,&id)?});
    store::save_receipt(
        &tx,
        &d.id,
        "diary_reprocess",
        &input.request_id,
        &payload,
        &response,
    )?;
    tx.commit()?;
    crate::logging::write(
        json!({"timestamp":now(),"event":"diary_reprocess_queued","recording_id":id,"queue_position":"tail"}),
    );
    Ok(Json(response))
}
async fn diary_list(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(store::diary_list(&*s.lock()?)?))
}
async fn diary_get(State(s): State<Shared>, Path(id): Path<String>) -> Result<Json<Value>> {
    uuid(&id)?;
    let db = s.lock()?;
    let value = store::diary_file(&db, &id)?.ok_or_else(not_found)?;
    if let Some(text) = value["text"].as_str() {
        crate::diary::mirror_legacy_alias(&s, &db, &id, text)?;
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
        drop(tx);
        drop(db);
        crate::diary::reconcile(&s)?;
        mirror_current_diary_alias(&s, &id)?;
        return Ok(Json(v));
    }
    let old = store::diary_file(&tx, &id)?.ok_or_else(not_found)?;
    if old["file"]["revision"] != input.base_revision {
        let mut e = Error::conflict("FILE_CONFLICT", "File changed on server");
        e.current = Some(old);
        return Err(e);
    }
    if !input.deleted {
        crate::diary::check_asset_path(&s, &tx, &id, &input.name, false)?;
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
    tx.execute(
        "UPDATE diary_files SET name=?1,revision=?2,text=?3,deleted=?4,updated_at=?5 WHERE id=?6",
        params![input.name, rev as i64, text, input.deleted, now(), id],
    )?;
    tx.execute(
        "INSERT INTO diary_versions VALUES(?1,?2,?3,?4,?5)",
        params![id, rev as i64, text, input.name, input.deleted],
    )?;
    crate::diary::legacy_to_asset(&s, &tx, &id)?;
    let response = store::diary_file(&tx, &id)?.unwrap();
    store::save_receipt(&tx, &d.id, "diary", &input.request_id, &payload, &response)?;
    tx.commit()?;
    drop(db);
    crate::diary::reconcile(&s)?;
    mirror_current_diary_alias(&s, &id)?;
    Ok(Json(response))
}

fn mirror_current_diary_alias(s: &Shared, id: &str) -> Result<()> {
    let db = s.lock()?;
    if let Some(text) =
        store::diary_file(&db, id)?.and_then(|v| v["text"].as_str().map(str::to_owned))
    {
        crate::diary::mirror_legacy_alias(s, &db, id, &text)?;
    }
    Ok(())
}

async fn processing_config(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(crate::diary::envelope(&crate::diary::config(
        &*s.lock()?,
    )?)?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessingPut {
    request_id: Uuid,
    expected_etag: String,
    config: crate::diary::Config,
}
async fn processing_put(
    State(s): State<Shared>,
    Extension(d): Extension<Device>,
    Json(input): Json<ProcessingPut>,
) -> Result<Json<Value>> {
    Ok(Json(crate::diary::set_config(
        &s,
        &d.id,
        input.request_id,
        &input.expected_etag,
        input.config,
    )?))
}
async fn diary_types(State(s): State<Shared>) -> Result<Json<Value>> {
    Ok(Json(
        json!({"types":crate::diary::config(&*s.lock()?)?.diary_types.into_iter().filter(|t|t.enabled).map(|t|json!({"id":t.id,"name":t.name})).collect::<Vec<_>>()}),
    ))
}
async fn assets_list(State(s): State<Shared>) -> Result<Json<Value>> {
    {
        let mut db = s.lock()?;
        let tx = db.transaction()?;
        crate::diary::ensure_legacy(&s, &tx)?;
        tx.commit()?;
    }
    crate::diary::reconcile(&s)?;
    Ok(Json(crate::diary::list(&s, &*s.lock()?)?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetGet {
    revision: Option<u64>,
}
async fn asset_get(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<AssetGet>,
) -> Result<Response> {
    use std::os::unix::fs::OpenOptionsExt;
    uuid(&id)?;
    let meta = crate::diary::asset(&*s.lock()?, &id)?.ok_or_else(not_found)?;
    if q.revision.is_some_and(|r| meta["revision"] != r) {
        let mut e = Error::conflict("ASSET_CONFLICT", "Asset changed");
        e.current = Some(meta);
        return Err(e);
    }
    if meta["deleted"] == true {
        return Err(not_found());
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(
            s.root
                .join("asset_blobs")
                .join(meta["sha256"].as_str().unwrap()),
        )?;
    if !file.metadata()?.is_file() || file.metadata()?.len() != meta["size"].as_u64().unwrap() {
        return Err(Error::bad("Asset integrity failure"));
    }
    let stream =
        futures_util::stream::try_unfold(tokio::fs::File::from_std(file), |mut file| async move {
            use tokio::io::AsyncReadExt;
            let mut buf = vec![0u8; 65536];
            let n = file.read(&mut buf).await?;
            buf.truncate(n);
            Ok::<_, std::io::Error>(if n == 0 { None } else { Some((buf, file)) })
        });
    Response::builder()
        .header("content-type", "application/octet-stream")
        .header("content-length", meta["size"].as_u64().unwrap())
        .header("x-content-sha256", meta["sha256"].as_str().unwrap())
        .body(Body::from_stream(stream))
        .map_err(|_| Error::bad("Invalid asset response"))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetPut {
    request_id: Uuid,
    base_revision: u64,
    path: String,
    #[serde(default)]
    deleted: bool,
}
async fn asset_put(
    State(s): State<Shared>,
    Extension(d): Extension<Device>,
    Path(id): Path<String>,
    Query(q): Query<AssetPut>,
    body: Body,
) -> Result<Json<Value>> {
    uuid(&id)?;
    if !q.deleted {
        crate::diary::safe_path(&s.root.join("diary"), &q.path)?;
    }
    let temp = s
        .root
        .join("uploads")
        .join(format!("{}.part", Uuid::new_v4()));
    let result=async {
        let mut file=tokio::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temp).await?;let mut size=0u64;let mut digest=Sha256::new();let mut stream=body.into_data_stream();
        while let Some(chunk)=stream.next().await {let chunk=chunk.map_err(|_|Error::bad("Incomplete asset"))?;size+=chunk.len() as u64;if size>AUDIO_LIMIT as u64{return Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE,"TOO_LARGE","Asset exceeds 128 MiB"))}digest.update(&chunk);file.write_all(&chunk).await?;}
        if q.deleted&&size!=0{return Err(Error::bad("Deleted asset requires empty body"))}file.sync_all().await?;drop(file);let sha=format!("{:x}",digest.finalize());
        let payload=json!({"id":id,"path":q.path,"base_revision":q.base_revision,"deleted":q.deleted,"sha256":sha,"size":size});
        let response={let mut db=s.lock()?;let tx=db.transaction()?;
        if let Some(old)=store::receipt(&tx,&d.id,"diary_assets",&q.request_id,&payload)?{drop(tx);drop(db);crate::diary::reconcile(&s)?;return Ok(Json(old))}
        let old=crate::diary::asset(&tx,&id)?;if old.as_ref().map(|m|m["revision"].as_u64().unwrap()).unwrap_or(0)!=q.base_revision {let mut e=Error::conflict("ASSET_CONFLICT","Asset changed");e.current=old;return Err(e)}
        let blob=s.root.join("asset_blobs").join(&sha);if !blob.exists(){fs::rename(&temp,&blob)?;fs::File::open(blob.parent().unwrap())?.sync_all()?;}else if hash(&store::safe_read(&blob,AUDIO_LIMIT)?)!=sha{return Err(Error::bad("Asset integrity failure"))}
        let kind=old.as_ref().and_then(|v|v["kind"].as_str()).unwrap_or_else(||if q.path.ends_with(".md"){"note"}else if q.path.ends_with(".mp3"){"audio"}else{"text"});let recording=old.as_ref().and_then(|v|v["recording_id"].as_str());
        let meta=crate::diary::put_asset(&s,&tx,&id,&q.path,&sha,size,kind,recording,q.deleted)?;crate::diary::asset_to_legacy(&s,&tx,&meta)?;let response=json!({"file":meta});store::save_receipt(&tx,&d.id,"diary_assets",&q.request_id,&payload,&response)?;tx.commit()?;
        response};
        crate::diary::reconcile(&s)?;Ok(Json(response))
    }.await;
    let _ = tokio::fs::remove_file(temp).await;
    result
}
