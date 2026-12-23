//! The editing rules, against made-up presets and a made-up HX Edit.

mod common;

use common::{catalog, check_references, preset};
use rigkeeper_core::edit::{self, At, Cell};
use serde_json::{json, Value};

fn at(node: &str) -> At<'_> {
    At { path: 0, node }
}

#[test]
fn removing_a_block_renumbers_everything_that_names_the_later_ones() {
    let mut p = preset("A");
    edit::remove_block(
        &mut p,
        &At {
            path: 0,
            node: "block1",
        },
    )
    .unwrap();
    let get = |path: &str| p.pointer(path).cloned();
    assert_eq!(get("/tone/dsp0/block1/@position"), Some(json!(3)));
    assert_eq!(get("/tone/dsp0/block2/@position"), Some(json!(6)));
    assert_eq!(get("/tone/dsp0/block3"), None);
    assert_eq!(
        get("/tone/snapshot0/blocks/dsp0"),
        Some(json!({ "block0": true, "block1": true, "block2": true }))
    );
    assert_eq!(
        get("/tone/snapshot1/controllers/dsp0/block1/Mix/@value"),
        Some(json!(0.5))
    );
    assert_eq!(
        get("/tone/controller/dsp0/block1/Mix/@controller"),
        Some(json!(19))
    );
    assert_eq!(
        get("/tone/footswitch/dsp0"),
        Some(json!({ "block1": { "@fs_index": 2, "@fs_label": "Test Delay" } }))
    );
    assert_eq!(get("/tone/global/@cursor_group"), Some(json!("inputA")));
}

#[test]
fn bypass_in_another_snapshot_leaves_the_loaded_one_alone() {
    let mut p = preset("A");
    let at = At {
        path: 0,
        node: "block0",
    };
    edit::set_enabled(&mut p, &at, 1, false).unwrap();
    assert_eq!(p.pointer("/tone/dsp0/block0/@enabled"), Some(&json!(true)));
    assert_eq!(
        p.pointer("/tone/snapshot1/blocks/dsp0/block0"),
        Some(&json!(false))
    );
    edit::set_enabled(&mut p, &at, 0, false).unwrap();
    assert_eq!(p.pointer("/tone/dsp0/block0/@enabled"), Some(&json!(false)));
    assert_eq!(
        p.pointer("/tone/snapshot0/blocks/dsp0/block0"),
        Some(&json!(false))
    );
}

#[test]
fn blocks_move_only_where_the_path_has_a_cell() {
    let mut p = preset("A");
    let at = At {
        path: 0,
        node: "block0",
    };
    let cell = |row, position| Cell { row, position };
    assert!(
        edit::move_block(&mut p, &at, cell(1, 1)).is_err(),
        "before the split"
    );
    assert!(
        edit::move_block(&mut p, &at, cell(1, 5)).is_err(),
        "after the join"
    );
    assert!(
        edit::move_block(&mut p, &at, cell(0, 8)).is_err(),
        "off the end"
    );
    edit::move_block(&mut p, &at, cell(1, 3)).unwrap();
    assert_eq!(p.pointer("/tone/dsp0/block0/@path"), Some(&json!(1)));
    assert_eq!(
        p.pointer("/tone/dsp0/block2/@position"),
        Some(&json!(0)),
        "they swapped"
    );
    assert_eq!(p.pointer("/tone/dsp0/block2/@path"), Some(&json!(0)));
}

#[test]
fn names_must_fit_the_helix_screen() {
    let mut p = preset("A");
    assert!(edit::rename(&mut p, "  ").is_err());
    assert!(edit::rename(&mut p, "seventeen letters").is_err());
    assert!(edit::rename(&mut p, "caf\u{e9}").is_err());
    edit::rename(&mut p, "sixteen letters!").unwrap();
}

#[test]
fn removing_an_amp_takes_its_cab_and_renumbers_the_other() {
    let mut p = preset("A");
    edit::remove_block(&mut p, &at("block1")).unwrap();
    check_references(&p);
    let nodes = &p["tone"]["dsp0"];
    assert_eq!(
        nodes["block2"]["@cab"], "cab0",
        "the second amp follows its cab"
    );
    assert_eq!(nodes["cab0"]["Level"], 2);
    assert!(nodes.get("cab1").is_none());
    assert_eq!(
        p.pointer("/tone/snapshot1/controllers/dsp0/cab0/Level/@value"),
        Some(&json!(3))
    );
}

#[test]
fn a_knob_a_snapshot_controls_changes_only_in_that_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(dir.path());
    let mut p = preset("A");
    edit::set_param(&mut p, &catalog, &at("block2"), 1, "Mix", 0.75).unwrap();
    let own = |p: &Value| p["tone"]["dsp0"]["block2"]["Mix"].clone();
    let held = |p: &Value| {
        p["tone"]["snapshot1"]["controllers"]["dsp0"]["block2"]["Mix"]["@value"].clone()
    };
    assert_eq!(
        (own(&p), held(&p)),
        (
            preset("A")["tone"]["dsp0"]["block2"]["Mix"].clone(),
            json!(0.75)
        )
    );
    // Snapshot 1 holds no value for it, so there the block's own changes.
    edit::set_param(&mut p, &catalog, &at("block2"), 0, "Mix", 0.25).unwrap();
    assert_eq!((own(&p), held(&p)), (json!(0.25), json!(0.75)));
}

#[test]
fn settings_outside_their_range_or_unknown_are_refused_and_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(dir.path());
    let mut p = preset("A");
    for (id, value) in [
        ("Gain", 1.5),
        ("Gain", -0.1),
        ("Gain", f32::NAN),
        ("Gain", f32::INFINITY),
        ("Unknown", 0.5),
        ("Level", 0.0),
        ("@enabled", 0.0),
        ("@position", 3.0),
    ] {
        assert!(
            edit::set_param(&mut p, &catalog, &at("block0"), 0, id, value).is_err(),
            "{id} {value}"
        );
    }
    assert!(edit::set_param(&mut p, &catalog, &at("block9"), 0, "Gain", 0.5).is_err());
    assert_eq!(p, preset("A"));
}

#[test]
fn a_new_block_has_its_defaults_and_is_on_in_every_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(dir.path());
    let mut p = preset("A");
    let free = Cell {
        row: 0,
        position: 4,
    };
    let key = edit::add_block(&mut p, &catalog, 0, free, "TestDelay", true).unwrap();
    check_references(&p);
    assert_eq!(key, "block4");
    let node = &p["tone"]["dsp0"][&key];
    assert_eq!(
        (&node["Mix"], &node["Time"]),
        (&json!(0.25), &json!(0.5)),
        "stereo defaults"
    );
    assert_eq!(
        (&node["@trails"], &node["@stereo"]),
        (&json!(false), &json!(true))
    );
    for n in 0..2 {
        assert_eq!(
            p["tone"][format!("snapshot{n}")]["blocks"]["dsp0"][&key],
            true
        );
    }
    let before = p.clone();
    for (cell, model) in [
        (free, "TestDelay"), // taken
        (
            Cell {
                row: 1,
                position: 0,
            },
            "TestDelay",
        ), // before the split
        (
            Cell {
                row: 0,
                position: 5,
            },
            "TestElsewhere",
        ),
        (
            Cell {
                row: 0,
                position: 5,
            },
            "NoSuchModel",
        ),
    ] {
        assert!(
            edit::add_block(&mut p, &catalog, 0, cell, model, false).is_err(),
            "{model}"
        );
    }
    assert_eq!(p, before);
}

/// The made-up preset costs 5 + 2 x (20 + 5) + 4 = 59 of the 75 a path has.
#[test]
fn a_path_cannot_be_given_more_than_it_can_run() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(dir.path());
    let mut p = preset("A");
    assert_eq!(edit::path_load(&p, &catalog, 0), 59.0);
    let free = Cell {
        row: 0,
        position: 4,
    };
    assert!(edit::add_block(&mut p, &catalog, 0, free, "TestHeavy", false).is_err());
    assert!(edit::change_model(&mut p, &catalog, &at("block0"), "TestHeavy", false).is_err());
    assert_eq!(p, preset("A"));
    edit::add_block(&mut p, &catalog, 1, free, "TestHeavy", false).unwrap();
    check_references(&p);
}

#[test]
fn changing_a_model_keeps_what_both_models_share() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog(dir.path());
    let mut p = preset("A");
    p["tone"]["controller"]["dsp0"]["block2"]["Time"] = json!({ "@controller": 1 });
    p["tone"]["dsp0"]["block2"]["Time"] = json!(1.5);
    edit::change_model(&mut p, &catalog, &at("block2"), "TestEcho", false).unwrap();
    check_references(&p);
    let node = &p["tone"]["dsp0"]["block2"];
    assert_eq!(node["Mix"], json!(0.10000000149011612), "kept");
    assert_eq!(node["Age"], json!(0.5), "new, at its default");
    assert!(node.get("Time").is_none());
    assert_eq!((&node["@path"], &node["@position"]), (&json!(1), &json!(3)));
    let pedals = &p["tone"]["controller"]["dsp0"]["block2"];
    assert_eq!(
        pedals,
        &json!({ "Mix": { "@controller": 19 } }),
        "Time's pedal is gone"
    );
    let switch = &p["tone"]["footswitch"]["dsp0"]["block2"];
    assert_eq!(switch, &json!({ "@fs_index": 2, "@fs_label": "Test Echo" }));

    // "Mix" on a drive is not the same setting as "Mix" on a delay.
    edit::change_model(&mut p, &catalog, &at("block2"), "TestDrive", false).unwrap();
    check_references(&p);
    assert_eq!(p["tone"]["dsp0"]["block2"]["Mix"], json!(1));
    assert!(p["tone"]["controller"]["dsp0"].get("block2").is_none());

    let before = p.clone();
    assert!(
        edit::change_model(&mut p, &catalog, &at("block1"), "TestDrive", false).is_err(),
        "has a cab"
    );
    assert_eq!(p, before);
}

#[test]
fn tempo_follows_the_snapshot_being_edited() {
    let mut p = preset("A");
    edit::set_tempo(&mut p, 1, 100.04).unwrap();
    assert_eq!(p["tone"]["snapshot1"]["@tempo"], json!(100));
    assert_eq!(
        p["tone"]["global"]["@tempo"],
        json!(120),
        "it loads with the other"
    );
    edit::set_tempo(&mut p, 0, 97.5).unwrap();
    assert_eq!(p["tone"]["snapshot0"]["@tempo"], json!(97.5));
    assert_eq!(p["tone"]["global"]["@tempo"], json!(97.5));
    for bpm in [19.9, 240.1, f64::NAN] {
        assert!(edit::set_tempo(&mut p, 0, bpm).is_err());
    }
}
