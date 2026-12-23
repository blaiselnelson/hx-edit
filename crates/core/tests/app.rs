//! The commands the window sends, run as the window runs them: open, edit,
//! undo and save, with made-up files and a made-up HX Edit.

mod common;

use std::path::{Path, PathBuf};

use common::{backup_file, check_references, preset, preset_file, presets_in, setlist_file, Dice};
use rigkeeper_core::app::App;
use rigkeeper_core::document::Document;
use rigkeeper_core::Result;
use serde_json::{json, Value};

struct Window {
    app: App,
    dir: tempfile::TempDir,
}

impl Window {
    fn new() -> Window {
        let dir = tempfile::tempdir().unwrap();
        let app = App::new(dir.path().join("data"));
        Window { app, dir }
    }

    /// With HX Edit's data already brought in, and this file open.
    fn with(name: &str, bytes: &[u8]) -> Window {
        let mut window = Window::new();
        let hx_edit = common::hx_edit(window.dir.path());
        window
            .run(json!({ "cmd": "importHxEdit", "path": hx_edit }))
            .unwrap();
        let path = window.file(name, bytes);
        window.run(json!({ "cmd": "open", "path": path })).unwrap();
        window
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        std::fs::write(self.path(name), bytes).unwrap();
        self.path(name)
    }

    fn run(&mut self, command: Value) -> Result<Value> {
        self.app.run(serde_json::from_value(command).unwrap())
    }

    fn edit(&mut self, setlist: usize, preset: usize, change: Value) -> Result<Value> {
        self.run(json!({ "cmd": "edit", "slot": slot(setlist, preset), "snapshot": 0, "change": change }))
    }

    fn state(&mut self) -> Value {
        self.run(json!({ "cmd": "state" })).unwrap()
    }

    /// Save a copy, and read back every preset in it.
    fn saved(&mut self) -> Vec<Vec<Value>> {
        let path = self.path("saved copy");
        self.run(json!({ "cmd": "save", "path": path })).unwrap();
        presets_in(&Document::open(&path).unwrap())
    }
}

fn slot(setlist: usize, preset: usize) -> Value {
    json!({ "setlist": setlist, "preset": preset })
}

fn rename(name: &str) -> Value {
    json!({ "do": "rename", "name": name })
}

#[test]
fn undo_and_redo_restore_every_preset_exactly() {
    let mut w = Window::with("b.hxb", &backup_file());
    let original = w.saved();
    w.edit(0, 0, rename("One")).unwrap();
    w.edit(
        1,
        1,
        json!({ "do": "remove", "at": { "path": 0, "node": "block1" } }),
    )
    .unwrap();
    w.run(json!({ "cmd": "swap", "slot": slot(0, 0), "with": slot(0, 2) }))
        .unwrap();
    let edited = w.saved();
    assert_ne!(edited, original);
    for _ in 0..3 {
        w.run(json!({ "cmd": "undo" })).unwrap();
    }
    assert!(w.app.dirty(), "undoing past a save is a change to save");
    assert_eq!(w.saved(), original);
    assert_eq!(
        std::fs::read(w.path("saved copy")).unwrap(),
        backup_file(),
        "byte for byte"
    );
    for _ in 0..3 {
        w.run(json!({ "cmd": "redo" })).unwrap();
    }
    assert_eq!(w.saved(), edited);
    w.run(json!({ "cmd": "redo" })).unwrap();
    assert_eq!(w.saved(), edited, "nothing left to redo");
}

#[test]
fn only_a_finished_save_counts_as_saved() {
    let mut w = Window::with("mine.hls", &setlist_file());
    assert!(!w.app.dirty());
    w.edit(0, 0, rename("New")).unwrap();
    assert!(w.app.dirty());
    let source = w.path("mine.hls");
    for bad in [source.clone(), w.path("no such folder/x.hls")] {
        assert!(w.run(json!({ "cmd": "save", "path": bad })).is_err());
        assert!(w.app.dirty());
        assert_eq!(w.state()["savedAs"], Value::Null);
    }
    assert!(
        w.run(json!({ "cmd": "save" })).is_err(),
        "it does not know where yet"
    );
    assert_eq!(std::fs::read(&source).unwrap(), setlist_file());
    w.run(json!({ "cmd": "save", "path": w.path("copy.hls") }))
        .unwrap();
    assert!(!w.app.dirty());
    w.edit(0, 0, rename("Newer")).unwrap();
    w.run(json!({ "cmd": "save" })).unwrap();
    let copy = Document::open(&w.path("copy.hls")).unwrap();
    assert_eq!(copy.setlists[0].presets[0]["meta"]["name"], "Newer");
}

/// Choosing a bad file must not cost the person the one they have open.
#[test]
fn a_file_that_does_not_open_leaves_the_open_one_alone() {
    let mut w = Window::with("mine.hls", &setlist_file());
    w.edit(0, 0, rename("Unsaved")).unwrap();
    let bad = w.file("bad.hls", b"nonsense");
    assert!(w.run(json!({ "cmd": "open", "path": bad })).is_err());
    assert!(w
        .run(json!({ "cmd": "open", "path": w.path("missing.hls") }))
        .is_err());
    assert!(w.app.dirty());
    assert_eq!(w.state()["undo"], "rename preset");
    assert_eq!(w.saved()[0][0]["meta"]["name"], "Unsaved");
}

#[test]
fn a_change_that_is_refused_changes_nothing() {
    let mut w = Window::with("mine.hls", &setlist_file());
    let place = json!({ "path": 0, "node": "block0" });
    for change in [
        rename(""),
        json!({ "do": "param", "at": place, "id": "Gain", "value": 9 }),
        json!({ "do": "paramText", "at": place, "id": "Gain", "text": "loud" }),
        json!({ "do": "move", "at": place, "row": 1, "position": 0 }),
        json!({ "do": "remove", "at": { "path": 0, "node": "inputA" } }),
        json!({ "do": "remove", "at": { "path": 7, "node": "block0" } }),
        json!({ "do": "somethingElse" }),
    ] {
        assert!(w.edit(0, 0, change.clone()).is_err(), "{change}");
    }
    assert!(w.edit(0, 1, rename("Empty slot")).is_err());
    assert!(w.edit(0, 99, rename("No slot")).is_err());
    assert!(w.edit(5, 0, rename("No setlist")).is_err());
    assert!(!w.app.dirty());
    assert_eq!(w.state()["undo"], Value::Null);
}

#[test]
fn typed_values_are_understood_in_the_units_shown() {
    let mut w = Window::with("one.hlx", &preset_file(&preset("A")));
    let place = json!({ "path": 0, "node": "block0" });
    w.edit(
        0,
        0,
        json!({ "do": "paramText", "at": place, "id": "Gain", "text": " 7.5 " }),
    )
    .unwrap();
    assert_eq!(w.saved()[0][0]["tone"]["dsp0"]["block0"]["Gain"], 0.75);
    let shown = w
        .run(json!({ "cmd": "preset", "slot": slot(0, 0), "snapshot": 0 }))
        .unwrap();
    let gain = &shown["paths"][0]["blocks"][0]["params"][0];
    assert_eq!(
        (&gain["name"], &gain["text"]),
        (&json!("Gain"), &json!("7.5"))
    );
}

#[test]
fn presets_copy_import_and_export_whole() {
    let mut w = Window::with("mine.hls", &setlist_file());
    assert!(
        w.run(json!({ "cmd": "paste", "slot": slot(0, 1) }))
            .is_err(),
        "nothing copied"
    );
    assert!(
        w.run(json!({ "cmd": "copy", "slot": slot(0, 1) })).is_err(),
        "an empty slot"
    );
    w.run(json!({ "cmd": "copy", "slot": slot(0, 0) })).unwrap();
    w.run(json!({ "cmd": "paste", "slot": slot(0, 1) }))
        .unwrap();
    let one = w.path("one.hlx");
    w.run(json!({ "cmd": "exportPreset", "slot": slot(0, 2), "path": one }))
        .unwrap();
    w.run(json!({ "cmd": "importPreset", "slot": slot(0, 0), "path": one }))
        .unwrap();
    assert_eq!(w.saved(), [[preset("C"), preset("A"), preset("C")]]);
    let source = w.path("mine.hls");
    assert!(w
        .run(json!({ "cmd": "exportPreset", "slot": slot(0, 0), "path": source }))
        .is_err());
    assert!(w
        .run(json!({ "cmd": "importPreset", "slot": slot(0, 0), "path": source }))
        .is_err());
    assert_eq!(std::fs::read(source).unwrap(), setlist_file());
}

#[test]
fn a_preset_for_another_device_is_kept_out() {
    let mut w = Window::with("mine.hls", &setlist_file());
    let mut other = preset("Other");
    for (device, fits) in [
        (common::HX_STOMP, false),
        (0x0021_0002, true),
        (0x0021_0004, true),
    ] {
        other["device"] = json!(device);
        let path = w.file("other.hlx", &preset_file(&other));
        let result = w.run(json!({ "cmd": "importPreset", "slot": slot(0, 1), "path": path }));
        assert_eq!(result.is_ok(), fits, "{device:#x}");
    }
}

/// Editing needs HX Edit's data, but reading and saving a file must not.
#[test]
fn files_still_open_and_save_without_hx_edits_data() {
    let mut w = Window::new();
    let path = w.file("mine.hls", &setlist_file());
    w.run(json!({ "cmd": "open", "path": path })).unwrap();
    let shown = w
        .run(json!({ "cmd": "preset", "slot": slot(0, 0), "snapshot": 0 }))
        .unwrap();
    assert_eq!(shown["paths"][0]["blocks"].as_array().unwrap().len(), 4);
    let place = json!({ "path": 0, "node": "block0" });
    assert!(w
        .edit(
            0,
            0,
            json!({ "do": "param", "at": place, "id": "Gain", "value": 0.5 })
        )
        .is_err());
    w.edit(0, 0, rename("Renamed")).unwrap();
    assert_eq!(w.saved()[0][0]["meta"]["name"], "Renamed");
}

#[test]
fn a_failed_import_keeps_the_data_already_there() {
    let mut w = Window::with("mine.hls", &setlist_file());
    let broken = w.path("broken");
    std::fs::create_dir_all(&broken).unwrap();
    let hx_edit = common::hx_edit(&broken);
    std::fs::write(hx_edit.join("Contents/Resources/delay.models"), "[{").unwrap();
    assert!(w
        .run(json!({ "cmd": "importHxEdit", "path": hx_edit }))
        .is_err());
    assert!(w
        .run(json!({ "cmd": "importHxEdit", "path": w.path("nowhere") }))
        .is_err());
    assert_eq!(w.state()["hasData"], true);
    assert_eq!(
        App::new(w.path("data"))
            .run(serde_json::from_value(json!({ "cmd": "state" })).unwrap())
            .unwrap()["hasData"],
        true
    );
}

/// Hundreds of mixed edits. After each one the file must save, read back and
/// hold together; afterwards undo must lead all the way back.
#[test]
fn long_editing_sessions_never_damage_a_file() {
    const MODELS: [&str; 6] = [
        "TestDrive",
        "TestDelay",
        "TestEcho",
        "TestAmp",
        "TestCab",
        "TestHeavy",
    ];
    for seed in 1..=4u64 {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ seed);
        let mut w = Window::with("b.hxb", &backup_file());
        let original = w.saved();
        let mut done = 0;
        for step in 0..150 {
            let place = json!({ "path": dice.roll(2), "node": format!("block{}", dice.roll(6)) });
            let (row, position) = (dice.roll(2), dice.roll(9));
            let model = MODELS[dice.roll(MODELS.len())];
            let stereo = dice.roll(2) == 1;
            let change = match dice.roll(9) {
                0 => rename(&format!("Name {step}")),
                1 => json!({ "do": "tempo", "bpm": 20 + dice.roll(220) }),
                2 => json!({ "do": "enabled", "at": place, "on": stereo }),
                3 => {
                    json!({ "do": "param", "at": place, "id": "Mix", "value": dice.roll(100) as f64 / 99.0 })
                }
                4 => json!({ "do": "move", "at": place, "row": row, "position": position }),
                5 | 6 => {
                    json!({ "do": "add", "path": place["path"], "row": row, "position": position,
                                 "model": model, "stereo": stereo })
                }
                7 => json!({ "do": "remove", "at": place }),
                _ => json!({ "do": "model", "at": place, "model": model, "stereo": stereo }),
            };
            let command = match dice.roll(12) {
                0 => json!({ "cmd": "undo" }),
                1 => json!({ "cmd": "redo" }),
                2 => {
                    json!({ "cmd": "swap", "slot": slot(0, dice.roll(3)), "with": slot(1, dice.roll(3)) })
                }
                _ => json!({ "cmd": "edit", "slot": slot(dice.roll(2), dice.roll(2)),
                             "snapshot": dice.roll(2), "change": change }),
            };
            if w.run(command).is_ok() {
                done += 1;
                for preset in w
                    .saved()
                    .iter()
                    .flatten()
                    .filter(|p| p.get("tone").is_some())
                {
                    check_references(preset);
                }
            }
        }
        assert!(done > 50, "only {done} edits were allowed");
        let last = w.saved();
        while w.state()["undo"] != Value::Null {
            w.run(json!({ "cmd": "undo" })).unwrap();
        }
        assert_eq!(w.saved(), original);
        while w.state()["redo"] != Value::Null {
            w.run(json!({ "cmd": "redo" })).unwrap();
        }
        assert_eq!(w.saved(), last);
    }
}

#[test]
fn the_picker_offers_only_what_can_be_added() {
    let mut w = Window::with("one.hlx", &preset_file(&preset("A")));
    let shelves = w.run(json!({ "cmd": "browse" })).unwrap();
    let offered: Vec<&str> = shelves
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["models"].as_array().unwrap())
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        offered,
        [
            "TestDrive",
            "TestHeavy",
            "TestDelay",
            "TestEcho",
            "TestAmp",
            "TestCab"
        ]
    );
    let empty = json!({ "path": 1, "row": 0, "position": 0 });
    for model in offered {
        let mut change = empty.clone();
        change["do"] = json!("add");
        change["model"] = json!(model);
        change["stereo"] = json!(false);
        assert_eq!(w.edit(0, 0, change).unwrap()["added"], "block0", "{model}");
        w.run(json!({ "cmd": "undo" })).unwrap();
    }
    assert!(Path::new(&w.path("one.hlx")).exists());
}
