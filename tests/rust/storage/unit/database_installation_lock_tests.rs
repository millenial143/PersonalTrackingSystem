use super::*;
use std::{sync::mpsc, thread};

#[test]
fn public_database_reads_wait_for_first_initialization() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    thread::scope(|scope| {
        let guard = installation_lock(root).unwrap();
        let pending = root.join("tasks.sqlite3");
        reserve(&pending).unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let started_info = started_tx.clone();
        let result_info = result_tx.clone();
        scope.spawn(move || {
            started_info.send(()).unwrap();
            result_info
                .send(database_info(root).map(|info| info["database_id"].clone()))
                .unwrap();
        });
        scope.spawn(move || {
            started_tx.send(()).unwrap();
            result_tx
                .send(active_database_id(root).map(|id| json!(id)))
                .unwrap();
        });
        started_rx.recv().unwrap();
        started_rx.recv().unwrap();
        let early = result_rx.recv_timeout(Duration::from_millis(100));

        fs::remove_file(pending).unwrap();
        let (_, initialized) = initialize(root).unwrap();
        drop(guard);

        assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
        for _ in 0..2 {
            let read = result_rx
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(read, json!(initialized.database_id));
        }

        let store = crate::Store::new(root).unwrap();
        let info = store.request("database.get", json!({})).unwrap();
        assert_eq!(info["database_id"], json!(initialized.database_id));
    });
}
