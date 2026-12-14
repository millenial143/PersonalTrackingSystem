use pts_sync_server::{State, api, store, worker};
use std::{env, path::PathBuf};
#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{}: {}", e.code, e.message);
        std::process::exit(1)
    }
}
async fn run() -> pts_sync_server::Result<()> {
    let root = PathBuf::from(
        pts_sync_server::env_value("PTS_SERVER_DATA")
            .or_else(|| env::var("PTS_SERVER_DEFAULT_DATA").ok())
            .unwrap_or("./server-data".into()),
    );
    let args: Vec<_> = env::args().skip(1).collect();
    // Administrative commands remain usable even if processing settings are invalid.
    let serving = args.first().map(String::as_str).unwrap_or("serve") == "serve";
    let models = if serving {
        pts_sync_server::processing::from_environment()?
    } else {
        None
    };
    let state = State::open(root, models)?;
    match args.first().map(String::as_str).unwrap_or("serve") {
        "init" => {
            println!("{}", store::info(&*state.lock()?)?);
        }
        "key" if args.len() == 3 => {
            let (id, key) = store::issue_key(&*state.lock()?, &args[2], &args[1])?;
            println!("{}", serde_json::json!({"device_id":id,"key":key}));
        }
        "revoke" if args.len() == 2 => {
            pts_sync_server::uuid(&args[1])?;
            let n = state
                .lock()?
                .execute("UPDATE devices SET revoked=1 WHERE id=?1", [&args[1]])?;
            if n == 0 {
                return Err(pts_sync_server::Error::bad("Unknown device"));
            }
            println!("Device revoked");
        }
        "serve" => {
            let _process_lock = store::serve_lock(&state)?;
            let address = pts_sync_server::env_value("PTS_SERVER_BIND")
                .or_else(|| env::var("PTS_SERVER_DEFAULT_BIND").ok())
                .unwrap_or("127.0.0.1:18766".into());
            let listener = tokio::net::TcpListener::bind(&address).await?;
            if state.models.is_some() {
                tokio::spawn(worker::run(state.clone()));
            }
            println!("PTS sync server listening on {address}");
            axum::serve(listener, api::router(state))
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
        }
        _ => {
            return Err(pts_sync_server::Error::bad(
                "Usage: pts-sync-server [serve|init|key desktop|mobile NAME|revoke DEVICE_ID]",
            ));
        }
    }
    Ok(())
}
