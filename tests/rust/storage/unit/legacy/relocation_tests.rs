use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn setup() -> (tempfile::TempDir, Store, tempfile::TempDir, PathBuf, Value) {
    let data = tempfile::tempdir().unwrap();
    let store = Store::new(data.path()).unwrap();
    let folders = tempfile::tempdir().unwrap();
    let old = folders.path().join("old");
    fs::create_dir(&old).unwrap();
    let project = connect(&store, &old).unwrap();
    (data, store, folders, old, project)
}
fn connect(store: &Store, path: &Path) -> Result<Value> {
    store.request(
        "projects.connect",
        json!({"request_id":Uuid::new_v4(),"path":path}),
    )
}
fn registry_bytes(data: &Path) -> Vec<u8> {
    fs::read(data.join("registry.json")).unwrap()
}
fn assert_conflict(result: Result<Value>) {
    assert_eq!(json!(result.unwrap_err().code), "CONFLICT");
}

#[test]
fn moved_project_reconnect_preserves_tasks_identity_metadata_and_retry() {
    let (data, store, folders, old, project) = setup();
    let id = project["project_id"].clone();
    let task = store
        .request(
            "tasks.create",
            json!({"request_id":Uuid::new_v4(),"project_id":id,"title":"Keep me"}),
        )
        .unwrap();
    let task_relative = PathBuf::from(format!(
        ".tasks/tasks/{}.json",
        task["task"]["id"].as_str().unwrap()
    ));
    let raw = fs::read(old.join(&task_relative)).unwrap();
    let manifest = fs::read(old.join(".tasks/project.json")).unwrap();
    let before = store.registry().unwrap().0;
    let target = folders.path().join("nested/new");
    fs::create_dir(target.parent().unwrap()).unwrap();
    fs::rename(&old, &target).unwrap();
    let request = json!({"request_id":Uuid::new_v4(),"path":target});
    let result = store.request("projects.connect", request.clone()).unwrap();
    assert_eq!(result["project_id"], id);
    assert_eq!(result["canonical_path"], json!(target));
    let after = store.registry().unwrap().0;
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.projects.len(), before.projects.len());
    assert_eq!(
        after.projects[1].connected_at,
        before.projects[1].connected_at
    );
    assert_eq!(fs::read(target.join(&task_relative)).unwrap(), raw);
    assert_eq!(
        fs::read(target.join(".tasks/project.json")).unwrap(),
        manifest
    );
    let again = Store::new(data.path()).unwrap();
    assert_eq!(again.request("projects.connect", request).unwrap(), result);
    assert_eq!(again.registry().unwrap().0.revision, after.revision);
    assert_eq!(
        again
            .request(
                "tasks.get",
                json!({"project_id":id,"task_id":task["task"]["id"]})
            )
            .unwrap()["task"],
        task["task"]
    );
    assert!(!old.exists());
}

#[test]
fn existing_old_root_even_without_tasks_prevents_relocation() {
    let (data, store, folders, old, _) = setup();
    let target = folders.path().join("new");
    fs::rename(&old, &target).unwrap();
    fs::create_dir(&old).unwrap();
    let before = registry_bytes(data.path());
    assert_conflict(connect(&store, &target));
    assert_eq!(registry_bytes(data.path()), before);
    assert!(!old.join(".tasks").exists());
}

#[test]
fn old_root_symlink_or_symlink_ancestor_never_proves_absence() {
    let (data, store, folders, old, _) = setup();
    let target = folders.path().join("new");
    fs::rename(&old, &target).unwrap();
    let missing = folders.path().join("missing");
    symlink(&missing, &old).unwrap();
    let before = registry_bytes(data.path());
    assert_conflict(connect(&store, &target));
    assert_eq!(registry_bytes(data.path()), before);
    assert!(!missing_project_root(&old.join("child")).unwrap());
    fs::remove_file(&old).unwrap();
    symlink(folders.path(), &old).unwrap();
    assert!(!missing_project_root(&old.join("missing/child")).unwrap());
    assert!(missing_project_root(&folders.path().join("absent/child")).unwrap());
}

#[test]
fn inaccessible_old_root_is_not_treated_as_missing() {
    let (data, store, folders, old, _) = setup();
    let parent = folders.path().join("parent");
    fs::create_dir(&parent).unwrap();
    let hidden = parent.join("old");
    fs::rename(&old, &hidden).unwrap();
    connect(&store, &hidden).unwrap();
    let target = folders.path().join("new");
    fs::rename(&hidden, &target).unwrap();
    let before = registry_bytes(data.path());
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o0)).unwrap();
    let inaccessible = fs::symlink_metadata(&hidden).unwrap_err();
    assert_eq!(inaccessible.kind(), std::io::ErrorKind::PermissionDenied);
    let result = connect(&store, &target);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err());
    assert_eq!(registry_bytes(data.path()), before);
}

#[test]
fn registered_destination_cannot_be_taken_by_another_moved_id() {
    let (data, store, folders, old, _) = setup();
    let target = folders.path().join("other");
    fs::create_dir(&target).unwrap();
    connect(&store, &target).unwrap();
    fs::copy(
        old.join(".tasks/project.json"),
        target.join(".tasks/project.json"),
    )
    .unwrap();
    fs::rename(&old, folders.path().join("saved")).unwrap();
    let before = registry_bytes(data.path());
    assert_conflict(connect(&store, &target));
    assert_eq!(registry_bytes(data.path()), before);
}

#[test]
fn pending_connect_cannot_apply_receipt_to_replaced_manifest() {
    let (data, store, folders, old, _) = setup();
    let target = folders.path().join("new");
    fs::rename(&old, &target).unwrap();
    let before = registry_bytes(data.path());
    let request_id = Uuid::new_v4();
    let request = json!({"request_id":request_id,"path":target});
    store.request("projects.connect", request.clone()).unwrap();
    let receipt_path = data.path().join("journal").join(format!(
        "{}.json",
        hash(format!("owner:projects.connect:{request_id}").as_bytes())
    ));
    let mut receipt: Receipt = load(&receipt_path).unwrap().0;
    receipt.complete = false;
    fs::write(receipt_path, bytes(&receipt).unwrap()).unwrap();
    fs::write(data.path().join("registry.json"), &before).unwrap();
    let manifest_path = target.join(".tasks/project.json");
    let mut manifest: Project = load(&manifest_path).unwrap().0;
    manifest.id = Uuid::new_v4();
    fs::write(&manifest_path, bytes(&manifest).unwrap()).unwrap();
    assert_conflict(store.request("projects.connect", request));
    assert_eq!(registry_bytes(data.path()), before);
    assert_eq!(read_project(&target).unwrap().0.id, manifest.id);
}

#[test]
fn pending_relocation_rechecks_old_root_but_committed_replay_is_stable() {
    let (data, store, folders, old, _) = setup();
    let target = folders.path().join("new");
    fs::rename(&old, &target).unwrap();
    let before = registry_bytes(data.path());
    let request_id = Uuid::new_v4();
    let request = json!({"request_id":request_id,"path":target});
    let expected = store.request("projects.connect", request.clone()).unwrap();
    let after = registry_bytes(data.path());
    let receipt_path = data.path().join("journal").join(format!(
        "{}.json",
        hash(format!("owner:projects.connect:{request_id}").as_bytes())
    ));
    let mut receipt: Receipt = load(&receipt_path).unwrap().0;
    receipt.complete = false;
    let pending = bytes(&receipt).unwrap();
    fs::write(&receipt_path, &pending).unwrap();
    fs::write(data.path().join("registry.json"), &before).unwrap();
    fs::create_dir(&old).unwrap();
    assert_conflict(store.request("projects.connect", request.clone()));
    assert_eq!(registry_bytes(data.path()), before);
    fs::remove_dir(&old).unwrap();
    assert_eq!(
        store.request("projects.connect", request.clone()).unwrap(),
        expected
    );
    assert_eq!(registry_bytes(data.path()), after);
    // A reply lost after commit must still replay, even if the vacated path
    // has since been reused; the registry already points at the new location.
    fs::write(receipt_path, pending).unwrap();
    fs::create_dir(&old).unwrap();
    assert_eq!(
        store.request("projects.connect", request).unwrap(),
        expected
    );
    assert_eq!(registry_bytes(data.path()), after);
}

#[test]
fn personal_project_cannot_relocate_through_connect() {
    let (data, store, folders, _, _) = setup();
    let target = folders.path().join("personal-moved");
    fs::rename(data.path().join("personal"), &target).unwrap();
    let before = registry_bytes(data.path());
    assert_conflict(connect(&store, &target));
    assert_eq!(registry_bytes(data.path()), before);
}
