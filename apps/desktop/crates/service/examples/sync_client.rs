//! Headless entry point for the same owner coordinator used by Tauri.
//! Keys are read from a private file and never printed or accepted as argv text.
use clap::Parser;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    data_dir: PathBuf,
    #[arg(long)]
    method: String,
    #[arg(long)]
    params_file: Option<PathBuf>,
    #[arg(long)]
    key_file: Option<PathBuf>,
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut params: Value = if let Some(path) = args.params_file {
        serde_json::from_slice(&fs::read(path)?)?
    } else {
        json!({})
    };
    if let Some(path) = args.key_file {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.permissions().mode() & 0o077 != 0
            || metadata.len() > 4096
        {
            return Err(
                "Key file must be a private regular file (0600), at most 4096 bytes".into(),
            );
        }
        let mut token = String::new();
        file.take(4097).read_to_string(&mut token)?;
        if token.len() > 4096 {
            return Err("Key file exceeds 4096 bytes".into());
        }
        params["token"] = json!(token.trim());
    }
    let store = pts_storage::Store::new(&args.data_dir)?;
    if let Some(method) = args.method.strip_prefix("storage.") {
        let result = store.request(method, params)?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    let info = store.request("database.get", json!({}))?;
    let expected = info["context"].as_str().ok_or("Missing database context")?;
    let result = pts_service::sync::request(&args.data_dir, expected, &args.method, params)?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
