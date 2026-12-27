use crate::{AUDIO_LIMIT, Error, Result, State, TEXT_LIMIT, diary, hash, store};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportRequest {
    request_id: Uuid,
    diary_type: String,
}

struct Asset {
    id: String,
    path: String,
    sha: String,
    bytes: i64,
    uploaded_at: String,
    recording_id: Option<String>,
}

impl Asset {
    fn at(db: &Connection, path: &str, kind: &str) -> Result<Option<Self>> {
        Ok(db
            .query_row(
                "SELECT id, path, sha256, size, COALESCE((
                     SELECT json_extract(v.metadata,'$.updated_at') FROM diary_asset_versions v
                     WHERE v.id=a.id ORDER BY v.revision LIMIT 1
                 ),updated_at), recording_id FROM diary_assets a WHERE path=?1 AND kind=?2 AND deleted=0",
                params![path, kind],
                |r| {
                    Ok(Self {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        sha: r.get(2)?,
                        bytes: r.get(3)?,
                        uploaded_at: r.get(4)?,
                        recording_id: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    fn content(&self, state: &State, limit: usize) -> Result<Vec<u8>> {
        if self.sha.len() != 64 || !self.sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::bad("Invalid diary asset hash"));
        }
        let bytes = store::safe_read(&state.root.join("asset_blobs").join(&self.sha), limit)?;
        if bytes.len() as i64 != self.bytes || hash(&bytes) != self.sha {
            return Err(Error::bad("Diary asset integrity failure"));
        }
        Ok(bytes)
    }

    fn attach(&self, state: &State, db: &Connection, kind: &str, id: &str) -> Result<()> {
        diary::put_asset(
            state,
            db,
            &self.id,
            &self.path,
            &self.sha,
            self.bytes as u64,
            kind,
            Some(id),
            false,
        )?;
        Ok(())
    }
}

pub(crate) fn import(state: &State, device: &str, request: ImportRequest) -> Result<Value> {
    let payload = json!({"diary_type":request.diary_type});
    let response = {
        let mut db = state.lock()?;
        let tx = db.transaction()?;
        if let Some(response) = store::receipt(
            &tx,
            device,
            "diary_transcript_import",
            &request.request_id,
            &payload,
        )? {
            response
        } else {
            if !diary::config(&tx)?
                .diary_types
                .iter()
                .any(|t| t.id == request.diary_type && t.enabled)
            {
                return Err(Error::bad("Choose an enabled diary type"));
            }
            let paths = tx.prepare(
                "SELECT path FROM diary_assets WHERE kind='text' AND deleted=0 AND path GLOB 'Texts/*.txt' ORDER BY updated_at,path"
            )?.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            let mut queued = 0;
            let mut skipped = 0;
            for path in paths {
                let Some(id) = path
                    .strip_prefix("Texts/")
                    .and_then(|p| p.strip_suffix(".txt"))
                else {
                    continue;
                };
                if !import_pair(state, &tx, id, &path, &request)? {
                    skipped += 1;
                    continue;
                }
                queued += 1;
            }
            let response = json!({"queued":queued,"skipped":skipped});
            store::save_receipt(
                &tx,
                device,
                "diary_transcript_import",
                &request.request_id,
                &payload,
                &response,
            )?;
            tx.commit()?;
            response
        }
    };
    diary::reconcile(state)?;
    Ok(response)
}

fn import_pair(
    state: &State,
    db: &Connection,
    id: &str,
    text_path: &str,
    request: &ImportRequest,
) -> Result<bool> {
    let canonical = Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id);
    if !canonical
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM recordings WHERE id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(false);
    }
    let Some(text) = Asset::at(db, text_path, "text")? else {
        return Ok(false);
    };
    let Some(audio) = Asset::at(db, &format!("Recordings/{id}.mp3"), "audio")? else {
        return Ok(false);
    };
    if text.recording_id.is_some()
        || audio.recording_id.is_some()
        || text.bytes <= 0
        || text.bytes > TEXT_LIMIT as i64
        || audio.bytes <= 0
        || audio.bytes > AUDIO_LIMIT as i64
    {
        return Ok(false);
    }
    let bytes = text.content(state, TEXT_LIMIT)?;
    let Ok(transcript) = std::str::from_utf8(&bytes) else {
        return Ok(false);
    };
    if transcript.trim().is_empty() {
        return Ok(false);
    }
    let path = state.root.join("audio").join(format!("{id}.mp3"));
    let audio_bytes = audio.content(state, AUDIO_LIMIT)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            if hash(&store::safe_read(&path, AUDIO_LIMIT)?) != audio.sha {
                return Ok(false);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            store::atomic_file(&path, &audio_bytes)?
        }
        Err(e) => return Err(e.into()),
    }
    db.execute(
        "INSERT INTO recordings(id,kind,created_at,audio_sha256,audio_bytes,state,stage,transcript,diary_type,queue_order)
         VALUES(?1,'diary',?2,?3,?4,'transcribed','llm',?5,?6,(SELECT COALESCE(MAX(queue_order),0)+1 FROM recordings))",
        params![id,audio.uploaded_at,audio.sha,audio.bytes,transcript,request.diary_type],
    )?;
    db.execute(
        "INSERT INTO diary_reprocess(recording_id,request_id) VALUES(?1,?2)",
        params![id, request.request_id.to_string()],
    )?;
    text.attach(state, db, "text", id)?;
    audio.attach(state, db, "audio", id)?;
    Ok(true)
}
