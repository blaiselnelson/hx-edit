//! Files must survive opening, editing and saving. Everything here is made
//! up for the test: no real preset or Line 6 data is involved.

mod common;

use std::path::Path;

use base64::Engine;
use common::{
    backup_file, deflate, open, preset, preset_file, presets_in, setlist_file, setlist_file_of,
};
use hx_catalog::Container;
use rigkeeper_core::document::{self, Document, Kind, Setlist};
use rigkeeper_core::edit;
use serde_json::{json, Value};

#[test]
fn an_unedited_backup_is_written_back_byte_for_byte() {
    let bytes = backup_file();
    let doc = open(&bytes);
    assert_eq!(doc.kind, Kind::Backup);
    assert_eq!(doc.setlists[0].name, "First");
    assert_eq!(doc.setlists[1].name, "Second");
    assert_eq!(doc.encode().unwrap(), bytes);
}

#[test]
fn editing_a_backup_changes_only_that_setlist() {
    let bytes = backup_file();
    let mut doc = open(&bytes);
    edit::rename(&mut doc.setlists[1].presets[0], "Changed").unwrap();
    let written = doc.encode().unwrap();
    let (before, after) = (
        Container::parse(&bytes).unwrap(),
        Container::parse(&written).unwrap(),
    );
    for (a, b) in before.blocks.iter().zip(&after.blocks) {
        assert_eq!(a.tag, b.tag);
        assert_eq!(a.stored == b.stored, &a.tag != b"10LS", "{}", a.tag_str());
    }
    let back = open(&written);
    assert_eq!(back.setlists[1].presets, doc.setlists[1].presets);
    assert_eq!(back.setlists[0].presets, open(&bytes).setlists[0].presets);
}

#[test]
fn a_setlist_keeps_every_value_and_gets_a_valid_checksum() {
    let mut doc = open(&setlist_file());
    edit::rename(&mut doc.setlists[0].presets[0], "New name").unwrap();
    let written = doc.encode().unwrap();
    // The vendored reader checks size and checksum on its own.
    let theirs = hx_catalog::read_setlist_file(&written).unwrap();
    assert_eq!(theirs.presets[0].name, "New name");
    let back = open(&written);
    assert_eq!(back.setlists[0].presets, doc.setlists[0].presets);
    let mix = back.setlists[0].presets[0]
        .pointer("/tone/dsp0/block0/Mix")
        .unwrap();
    assert_eq!(mix.as_f64(), Some(0.10000000149011612));
}

#[test]
fn damaged_files_are_refused() {
    let mut wrapper: Value = serde_json::from_slice(&setlist_file()).unwrap();
    wrapper["compression"]["crc32"] = json!(1);
    let bad = serde_json::to_vec(&wrapper).unwrap();
    assert!(Document::from_bytes(&bad, Path::new("x")).is_err());
    let mut wrapper: Value = serde_json::from_slice(&setlist_file()).unwrap();
    wrapper["compression"]["decompressed_size"] = json!(1);
    let bad = serde_json::to_vec(&wrapper).unwrap();
    assert!(Document::from_bytes(&bad, Path::new("x")).is_err());
    let backup = backup_file();
    for cut in [0, 3, 30, backup.len() / 2, backup.len() - 1] {
        assert!(Document::from_bytes(&backup[..cut], Path::new("x")).is_err());
    }
}

#[test]
fn the_opened_file_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("mine.hls");
    std::fs::write(&source, setlist_file()).unwrap();
    let mut doc = Document::open(&source).unwrap();
    edit::rename(&mut doc.setlists[0].presets[0], "Changed").unwrap();
    assert!(doc.save(&source).is_err());
    #[cfg(unix)]
    {
        let link = dir.path().join("link.hls");
        std::os::unix::fs::symlink(&source, &link).unwrap();
        assert!(doc.save(&link).is_err());
    }
    assert_eq!(std::fs::read(&source).unwrap(), setlist_file());
    let copy = dir.path().join("copy.hls");
    doc.save(&copy).unwrap();
    assert_eq!(
        Document::open(&copy).unwrap().setlists[0].presets,
        doc.setlists[0].presets
    );
}

/// Whatever is saved must open again with the same presets, whichever of the
/// three kinds of file it is and whichever slot was edited.
#[test]
fn an_edit_to_any_slot_of_any_file_changes_only_that_slot() {
    for bytes in [preset_file(&preset("A")), setlist_file(), backup_file()] {
        let before = presets_in(&open(&bytes));
        for (list, presets) in before.iter().enumerate() {
            for slot in 0..presets.len() {
                let mut doc = open(&bytes);
                if edit::rename(&mut doc.setlists[list].presets[slot], "Changed").is_err() {
                    continue; // An empty slot has no name.
                }
                let mut expected = before.clone();
                expected[list][slot]["meta"]["name"] = json!("Changed");
                assert_eq!(presets_in(&open(&doc.encode().unwrap())), expected);
            }
        }
    }
}

#[test]
fn parts_of_a_file_rigkeeper_does_not_know_are_kept() {
    let source: Value = serde_json::from_slice(&preset_file(&preset("A"))).unwrap();
    let mut doc = open(&preset_file(&preset("A")));
    assert_eq!(doc.kind, Kind::Preset);
    edit::rename(&mut doc.setlists[0].presets[0], "B").unwrap();
    let written: Value = serde_json::from_slice(&doc.encode().unwrap()).unwrap();
    let mut expected = source.clone();
    expected["data"]["meta"]["name"] = json!("B");
    assert_eq!(written, expected);
    let order = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(order(&written), order(&source), "in the same order");

    let written: Value = serde_json::from_slice(&open(&setlist_file()).encode().unwrap()).unwrap();
    assert_eq!(written["later"], json!(["kept"]));
    assert_eq!(written["meta"]["name"], "Live");
}

/// The same, for the JSON packed inside a setlist and inside a backup.
#[test]
fn parts_of_a_packed_setlist_rigkeeper_does_not_know_are_kept() {
    let inner = json!({ "first": 1, "presets": [preset("A")], "meta": { "name": "Live", "x": 2 }, "last": [3] });
    let mut expected = inner.clone();
    expected["presets"][0]["meta"]["name"] = json!("B");

    let mut doc = open(&setlist_file_of(&inner.to_string()));
    edit::rename(&mut doc.setlists[0].presets[0], "B").unwrap();
    let written: Value = serde_json::from_slice(&doc.encode().unwrap()).unwrap();
    let packed = base64::engine::general_purpose::STANDARD
        .decode(written["encoded_data"].as_str().unwrap())
        .unwrap();
    let raw: Value = serde_json::from_reader(flate2::read::ZlibDecoder::new(&packed[..])).unwrap();
    assert_eq!(raw, expected);

    let mut container = Container::parse(&backup_file()).unwrap();
    let raw = json!({ "schema": "L6Setlist", "data": inner, "later": true }).to_string();
    container.blocks[2].raw_len = raw.len() as u64;
    container.blocks[2].stored = deflate(raw.as_bytes());
    let mut doc = open(&container.encode());
    edit::rename(&mut doc.setlists[1].presets[0], "B").unwrap();
    let written = Container::parse(&doc.encode().unwrap()).unwrap();
    let raw: Value = serde_json::from_slice(&written.blocks[2].decompress().unwrap()).unwrap();
    assert_eq!(
        raw,
        json!({ "schema": "L6Setlist", "data": expected, "later": true })
    );
}

/// Numbers must come back digit for digit: `1.0` and `1` mean different
/// types to HX Edit, and rounding would slowly drift a sound.
#[test]
fn numbers_keep_their_exact_digits() {
    let numbers = "[0.30000001192092896,0.1,1.0,1,-0.0,-60.0,0.0,1e-7,5e-324,58720256,-9007199254740993,18446744073709551615]";
    let tone = r#"{"tone":{"dsp0":{"block0":{"Values":NUMBERS}}}}"#.replace("NUMBERS", numbers);
    let setlist = open(&setlist_file_of(&format!(r#"{{"presets":[{tone}]}}"#)));
    let preset = open(format!(r#"{{"schema":"L6Preset","data":{tone}}}"#).as_bytes());
    for doc in [setlist, preset] {
        let back = open(&doc.encode().unwrap());
        assert_eq!(
            back.setlists[0].presets[0]["tone"]["dsp0"]["block0"]["Values"].to_string(),
            numbers
        );
    }
}

/// A file cut short, by a full disk or a dropped download, must never open
/// as if it were whole.
#[test]
fn a_file_cut_short_anywhere_is_refused() {
    for bytes in [preset_file(&preset("A")), setlist_file(), backup_file()] {
        for cut in 0..bytes.len() {
            assert!(
                Document::from_bytes(&bytes[..cut], Path::new("x")).is_err(),
                "cut to {cut} of {} bytes",
                bytes.len()
            );
        }
    }
}

/// Setlists and backups carry checksums. Damage to one bit must be refused,
/// or else be somewhere that leaves every preset as it was.
#[test]
fn a_damaged_bit_never_changes_a_preset_unnoticed() {
    for bytes in [setlist_file(), backup_file()] {
        let good = presets_in(&open(&bytes));
        let mut refused = 0;
        for at in 0..bytes.len() {
            for bit in 0..8 {
                let mut bad = bytes.clone();
                bad[at] ^= 1 << bit;
                match Document::from_bytes(&bad, Path::new("x")) {
                    Err(_) => refused += 1,
                    Ok(doc) => {
                        for presets in presets_in(&doc) {
                            assert!(good.contains(&presets), "byte {at}, bit {bit}");
                        }
                    }
                }
            }
        }
        assert!(refused > bytes.len() * 4, "only {refused} refused");
    }
}

#[test]
fn files_that_are_not_helix_files_are_refused() {
    for text in [
        "",
        "hello",
        "[]",
        "{}",
        "null",
        "AF6L",
        r#"{"schema":"L6Something","data":{"tone":{}}}"#,
        r#"{"schema":"L6Preset"}"#,
        r#"{"schema":"L6Preset","data":{"tone":3}}"#,
        r#"{"schema":"L6Setlist"}"#,
        r#"{"schema":"L6Setlist","encoded_data":"!!!"}"#,
    ] {
        assert!(
            Document::from_bytes(text.as_bytes(), Path::new("x")).is_err(),
            "{text}"
        );
    }
    for raw in ["{}", r#"{"presets":3}"#, r#"{"presets":[1]}"#, "not json"] {
        assert!(
            Document::from_bytes(&setlist_file_of(raw), Path::new("x")).is_err(),
            "{raw}"
        );
    }
}

#[test]
fn a_backup_from_an_unknown_format_or_with_a_repeated_setlist_is_refused() {
    let edited = |change: fn(&mut Container)| {
        let mut container = Container::parse(&backup_file()).unwrap();
        change(&mut container);
        Document::from_bytes(&container.encode(), Path::new("x"))
    };
    assert!(edited(|_| ()).is_ok());
    assert!(edited(|c| c.version = 2).is_err());
    assert!(edited(|c| c.blocks[2].tag = *b"00LS").is_err());
    assert!(edited(|c| c.blocks.truncate(2)).is_err(), "no setlists");
}

/// If a save fails, what was already at that name must still be there.
#[test]
fn a_save_that_fails_leaves_the_existing_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("kept.hls");
    std::fs::write(&target, "older copy").unwrap();

    // A preset that would not read back as itself.
    let mut doc = open(&setlist_file());
    doc.setlists[0].presets[0] = json!("not a preset");
    assert!(doc.save(&target).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"older copy");
    assert!(document::save_preset(&target, &json!({ "no": "tone" })).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"older copy");

    // More setlists than the file has room for: it would write, but it would
    // not read back as what the person sees.
    for bytes in [setlist_file(), backup_file()] {
        let mut doc = open(&bytes);
        doc.setlists.push(Setlist {
            name: "Extra".into(),
            presets: vec![preset("Lost")],
        });
        assert!(doc.save(&target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"older copy");
    }

    let doc = open(&setlist_file());
    assert!(doc.save(&dir.path().join("no such folder/x.hls")).is_err());
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "no half-written files: {left:?}");

    doc.save(&target).unwrap();
    assert_eq!(
        presets_in(&Document::open(&target).unwrap()),
        presets_in(&doc)
    );
}

#[test]
fn an_exported_preset_is_the_same_preset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.hlx");
    document::save_preset(&path, &preset("Solo")).unwrap();
    let doc = Document::open(&path).unwrap();
    assert_eq!(doc.kind, Kind::Preset);
    assert_eq!(doc.setlists[0].presets, [preset("Solo")]);
}
