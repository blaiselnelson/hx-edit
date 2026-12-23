//! Data saved by 0.1.0, when the app was called Patchwright.
//!
//! These set the home folder, which the whole process shares, so there is
//! only one test here and it has this file to itself.

mod common;

use std::path::Path;

use rigkeeper_core::app::{data_folder, App, DATA};
use rigkeeper_core::catalog;
use serde_json::json;

fn has_data() -> bool {
    let state =
        App::new(data_folder()).run(serde_json::from_value(json!({ "cmd": "state" })).unwrap());
    state.unwrap()["hasData"] == true
}

fn folder(home: &Path, name: &str) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
            .join(name)
            .join(DATA)
    } else {
        home.join(".local/share")
            .join(name.to_lowercase())
            .join(DATA)
    }
}

#[test]
fn data_from_patchwright_is_brought_over_once_and_left_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let hx_edit = common::hx_edit(dir.path());

    // Someone who never had Patchwright.
    let home = dir.path().join("new person");
    std::env::set_var("HOME", &home);
    assert!(!has_data());
    assert!(!folder(&home, "Rigkeeper").exists());

    // Someone who did.
    let home = dir.path().join("old friend");
    std::env::set_var("HOME", &home);
    let (old, new) = (folder(&home, "Patchwright"), folder(&home, "Rigkeeper"));
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    catalog::import(&hx_edit, &old).unwrap();
    let count = std::fs::read_dir(&old).unwrap().count();
    assert!(has_data());
    assert_eq!(std::fs::read_dir(&new).unwrap().count(), count);
    assert_eq!(
        std::fs::read_dir(&old).unwrap().count(),
        count,
        "Patchwright still works"
    );

    // Starting again must not replace what Rigkeeper has by now.
    std::fs::write(new.join("marker"), "").unwrap();
    assert!(has_data());
    assert!(new.join("marker").exists());
    std::fs::remove_dir_all(&old).unwrap();
    assert!(has_data(), "it does not need the old copy");

    // Damaged old data: start as if new, and leave it where it is.
    let home = dir.path().join("unlucky");
    std::env::set_var("HOME", &home);
    let old = folder(&home, "Patchwright");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    catalog::import(&hx_edit, &old).unwrap();
    std::fs::write(old.join("delay.models"), "[{").unwrap();
    assert!(!has_data());
    assert!(!folder(&home, "Rigkeeper").exists());
    assert!(old.join("delay.models").exists());
}
