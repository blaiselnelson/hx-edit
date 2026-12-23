//! Checks against real HX Edit data and exports, which cannot be shared, so
//! these run only when told where to find them:
//!
//!     RIGKEEPER_HX_EDIT="/Applications/Line 6/HX Edit.app" \
//!     RIGKEEPER_FILES=~/helix-exports cargo test -p rigkeeper-core -- --nocapture

use std::collections::BTreeMap;
use std::path::PathBuf;

use rigkeeper_core::catalog::{self, file_value, Catalog};
use rigkeeper_core::document::{is_empty, Document, Kind};
use rigkeeper_core::edit::{self, At};
use rigkeeper_core::view;
use serde_json::{json, Value};

fn setup() -> Option<(tempfile::TempDir, Catalog, Vec<Document>)> {
    let vars = ["RIGKEEPER_HX_EDIT", "RIGKEEPER_FILES"].map(std::env::var_os);
    let [Some(app), Some(files)] = vars else {
        println!("SKIPPED: RIGKEEPER_HX_EDIT and RIGKEEPER_FILES are not set");
        return None;
    };
    let dir = tempfile::tempdir().unwrap();
    let catalog = catalog::import(&PathBuf::from(app), &dir.path().join("data")).unwrap();
    let docs: Vec<Document> = std::fs::read_dir(files)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e == "hlx" || e == "hls" || e == "hxb")
        })
        .map(|p| Document::open(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .collect();
    assert!(!docs.is_empty(), "no Helix files in RIGKEEPER_FILES");
    Some((dir, catalog, docs))
}

fn presets(docs: &[Document]) -> impl Iterator<Item = &Value> {
    docs.iter()
        .flat_map(|d| &d.setlists)
        .flat_map(|s| &s.presets)
        .filter(|p| !is_empty(p))
}

fn nodes(preset: &Value) -> Vec<(usize, String, Value)> {
    (0..2)
        .flat_map(|path| {
            preset["tone"][format!("dsp{path}")]
                .as_object()
                .into_iter()
                .flatten()
                .map(move |(k, v)| (path, k.clone(), v.clone()))
        })
        .collect()
}

#[test]
fn real_files_save_without_losing_anything() {
    let Some((_dir, _, docs)) = setup() else {
        return;
    };
    for doc in &docs {
        let bytes = doc.encode().unwrap();
        let back = Document::from_bytes(&bytes, &doc.source).unwrap();
        for (a, b) in doc.setlists.iter().zip(&back.setlists) {
            assert_eq!(a.presets, b.presets, "{}", doc.source.display());
        }
        if doc.kind == Kind::Backup {
            assert_eq!(bytes, std::fs::read(&doc.source).unwrap());
        }
    }
}

/// New blocks should have exactly the fields HX Edit gives the same model.
#[test]
fn new_blocks_look_like_the_ones_hx_edit_writes() {
    let Some((_dir, catalog, docs)) = setup() else {
        return;
    };
    let (mut checked, mut different) = (0, BTreeMap::new());
    for (_, key, real) in presets(&docs).flat_map(nodes) {
        let id = real["@model"].as_str().unwrap_or("");
        if edit::block_number(&key).is_none() || real.get("@cab").is_some() {
            continue;
        }
        let Ok(mut ours) = catalog.new_block(id, catalog::is_stereo(&real)) else {
            continue;
        };
        ours.insert("@path".into(), json!(0));
        ours.insert("@position".into(), json!(0));
        checked += 1;
        let real = real.as_object().unwrap();
        let mut notes: Vec<String> = Vec::new();
        notes.extend(
            real.keys()
                .filter(|k| !ours.contains_key(*k))
                .map(|k| format!("missing {k}")),
        );
        notes.extend(
            ours.keys()
                .filter(|k| !real.contains_key(*k))
                .map(|k| format!("extra {k}")),
        );
        for (k, v) in &ours {
            if let Some(r) = real.get(k) {
                if std::mem::discriminant(r) != std::mem::discriminant(v)
                    || (k == "@type" && r != v)
                {
                    notes.push(format!("{k} is {r}, ours {v}"));
                }
            }
        }
        if !notes.is_empty() {
            different.entry(id.to_owned()).or_insert(notes);
        }
    }
    println!(
        "{checked} real blocks compared, {} models differ",
        different.len()
    );
    for (id, notes) in &different {
        println!("  {id}: {}", notes.join(", "));
    }
    assert!(different.is_empty());
}

/// Setting every knob to the value it already has must change nothing.
#[test]
fn setting_a_knob_to_its_own_value_changes_nothing() {
    let Some((_dir, catalog, docs)) = setup() else {
        return;
    };
    let (mut set, mut refused) = (0, BTreeMap::new());
    for preset in presets(&docs) {
        let snapshot = edit::current_snapshot(preset);
        for (path, key, node) in nodes(preset) {
            let model = node["@model"].as_str().unwrap_or("");
            for (id, value) in node.as_object().unwrap() {
                let Some(param) = catalog.param(model, id) else {
                    continue;
                };
                if matches!(id.as_str(), "@enabled" | "@stereo") {
                    continue;
                }
                let v = edit::value_as_f32(value).unwrap();
                let mut copy = preset.clone();
                let at = At { path, node: &key };
                match edit::set_param(&mut copy, &catalog, &at, snapshot, id, v) {
                    Ok(()) => assert!(
                        (edit::value_as_f32(&copy["tone"][format!("dsp{path}")][&key][id])
                            .unwrap()
                            - v)
                            .abs()
                            <= (param.max - param.min).abs() * 1e-4
                            && std::mem::discriminant(&file_value(param.kind, v))
                                == std::mem::discriminant(value),
                        "{model} {id}: {value}"
                    ),
                    Err(_) => {
                        refused.insert(
                            format!("{model} {id}"),
                            (value.clone(), param.min, param.max),
                        );
                    }
                }
                set += 1;
            }
        }
    }
    println!("{set} settings checked; out of range in the file: {refused:?}");
}

#[test]
fn every_real_preset_can_be_shown() {
    let Some((_dir, catalog, docs)) = setup() else {
        return;
    };
    let (mut blocks, mut unknown, mut stray) = (0, 0, 0);
    for preset in presets(&docs) {
        let shown = view::preset(preset, Some(&catalog), 0);
        for path in shown["paths"].as_array().unwrap() {
            let cells = path["cells"].as_array().unwrap();
            for block in path["blocks"].as_array().unwrap() {
                blocks += 1;
                unknown += usize::from(block["known"] == false);
                stray += usize::from(!cells.contains(&json!([block["row"], block["position"]])));
            }
        }
    }
    println!("{blocks} blocks shown, {unknown} unknown models, {stray} outside the grid");
    assert_eq!((unknown, stray), (0, 0));
}

/// A folder read from a device opens for viewing, and refuses edits.
#[test]
fn a_device_backup_can_be_viewed_but_not_edited() {
    let Some((dir, _, _)) = setup() else { return };
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../vendor/hx-proto/tests/fixtures");
    let bundle = dir.path().join("b.hxbundle");
    std::fs::create_dir_all(bundle.join("presets")).unwrap();
    std::fs::copy(
        fixtures.join("gen-04-full-rig.hxpreset"),
        bundle.join("presets/000 Rig.hxpreset"),
    )
    .unwrap();
    let manifest = json!({
        "version": 1, "device": "Helix Floor", "firmware": "3.80", "captured": 0,
        "setlists": ["ONE"], "presets": ["Rig", ""], "irs": {}, "globals": 0,
    });
    std::fs::write(bundle.join("manifest.json"), manifest.to_string()).unwrap();

    let store = dir.path().join("app");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::rename(dir.path().join("data"), store.join("hx-edit-data")).unwrap();
    let mut app = rigkeeper_core::app::App::new(store);
    let mut run = |command: Value| app.run(serde_json::from_value(command).unwrap());
    run(json!({ "cmd": "open", "path": bundle })).unwrap();
    let slot = json!({ "setlist": 0, "preset": 0 });
    let shown = run(json!({ "cmd": "preset", "slot": slot, "snapshot": 0 })).unwrap();
    let blocks = shown["paths"][0]["blocks"].as_array().unwrap();
    println!(
        "{}",
        blocks
            .iter()
            .map(|b| b["name"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(blocks.len() > 3 && blocks.iter().all(|b| b["known"] == true));
    let rename = json!({ "cmd": "edit", "slot": slot, "snapshot": 0, "change": { "do": "rename", "name": "X" } });
    assert!(run(rename).is_err());
    assert!(run(json!({ "cmd": "save", "path": dir.path().join("x.hxb") })).is_err());
    assert!(
        run(json!({ "cmd": "exportPreset", "slot": slot, "path": dir.path().join("x.hlx") }))
            .is_err()
    );
}

/// Every name that snapshots, controllers, footswitches and amps use must
/// belong to a node that exists.
fn check_references(preset: &Value) {
    let tone = preset["tone"].as_object().unwrap();
    let mut holders = vec![&tone["global"]];
    holders.extend(
        ["controller", "footswitch"]
            .iter()
            .filter_map(|k| tone.get(*k)),
    );
    for n in 0..8 {
        if let Some(s) = tone.get(&format!("snapshot{n}")) {
            holders.extend(["blocks", "controllers"].iter().filter_map(|k| s.get(*k)));
        }
    }
    for path in ["dsp0", "dsp1"] {
        for holder in &holders {
            for key in holder
                .get(path)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(k, _)| k)
            {
                assert!(tone[path].get(key).is_some(), "{key} is named but missing");
            }
        }
        let nodes = tone[path].as_object().unwrap();
        for node in nodes.values() {
            if let Some(cab) = node.get("@cab").and_then(Value::as_str) {
                assert!(nodes.contains_key(cab), "{cab} is named but missing");
            }
        }
        let count = nodes
            .keys()
            .filter(|k| edit::block_number(k).is_some())
            .count();
        assert!(
            (0..count).all(|n| nodes.contains_key(&format!("block{n}"))),
            "a gap in the numbers"
        );
    }
}

#[test]
fn edits_to_real_presets_leave_no_loose_ends() {
    let Some((_dir, catalog, docs)) = setup() else {
        return;
    };
    let (mut removed, mut changed, mut added) = (0, 0, 0);
    for preset in presets(&docs) {
        check_references(preset);
        for (path, key, node) in nodes(preset) {
            if edit::block_number(&key).is_none() {
                continue;
            }
            let at = At { path, node: &key };
            let mut copy = preset.clone();
            edit::remove_block(&mut copy, &at).unwrap();
            check_references(&copy);
            removed += 1;

            // Put the same kind of block back in the space.
            let cell = edit::Cell {
                row: node["@path"].as_i64().unwrap_or(0),
                position: node["@position"].as_i64().unwrap(),
            };
            let model = node["@model"].as_str().unwrap();
            if edit::add_block(&mut copy, &catalog, path, cell, model, false).is_ok() {
                check_references(&copy);
                added += 1;
            }
            let mut copy = preset.clone();
            if edit::change_model(&mut copy, &catalog, &at, "HD2_DelaySimpleDelay", true).is_ok() {
                check_references(&copy);
                changed += 1;
            }
        }
    }
    println!("{removed} removed, {added} added back, {changed} changed");
    assert!(added > 0 && changed > 0);
}

#[test]
fn data_saved_under_the_old_name_is_brought_over_once() {
    let Some((dir, catalog, _)) = setup() else {
        return;
    };
    let (old, new) = (dir.path().join("data"), dir.path().join("New/data"));
    catalog::adopt(&dir.path().join("nothing"), &new).unwrap();
    assert!(!new.exists());
    catalog::adopt(&old, &new).unwrap();
    assert_eq!(
        Catalog::load(&new).unwrap().inner.len(),
        catalog.inner.len()
    );
    assert!(old.is_dir(), "the old copy stays");
    let marker = new.join("kept");
    std::fs::write(&marker, "").unwrap();
    catalog::adopt(&old, &new).unwrap();
    assert!(marker.exists(), "data already there is not replaced");
}
