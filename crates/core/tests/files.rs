//! Files must survive opening, editing and saving. Everything here is made
//! up for the test: no real preset or Line 6 data is involved.

use std::io::Write;
use std::path::Path;

use base64::Engine;
use hx_catalog::{Block, Container};
use patchwright_core::document::{crc32, Document, Kind};
use patchwright_core::edit::{self, At, Cell};
use serde_json::{json, Value};

fn block(position: i64, row: i64) -> Value {
    json!({ "@model": "Test", "@enabled": true, "@no_snapshot_bypass": false,
            "@path": row, "@position": position, "Mix": 0.10000000149011612, "Unknown": {"a": [1, 2.5]} })
}

fn preset(name: &str) -> Value {
    let states = json!({ "dsp0": { "block0": true, "block1": false, "block2": true } });
    json!({
        "meta": { "name": name, "build_sha": "x" },
        "device": 2162689,
        "tone": {
            "dsp0": {
                "inputA": { "@input": 1 },
                "block0": block(0, 0), "block1": block(1, 0), "block2": block(3, 1),
                "split": { "@position": 2 }, "join": { "@position": 5 },
                "cab0": { "@model": "Cab" }
            },
            "dsp1": {},
            "global": { "@topology0": "SABJ", "@topology1": "A", "@current_snapshot": 0,
                        "@tempo": 120, "@cursor_group": "block2" },
            "snapshot0": { "@name": "ONE", "@tempo": 120, "blocks": states },
            "snapshot1": { "@name": "TWO", "@tempo": 90, "blocks": states,
                "controllers": { "dsp0": { "block2": { "Mix": { "@value": 0.5 } } } } },
            "controller": { "dsp0": { "block2": { "Mix": { "@controller": 19 } } } },
            "footswitch": { "dsp0": { "block1": { "@fs_index": 1 }, "block2": { "@fs_index": 2 } } }
        },
        "device_version": 58720256
    })
}

fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(bytes).unwrap();
    z.finish().unwrap()
}

fn setlist_file() -> Vec<u8> {
    let raw = json!({ "meta": { "name": "Live" }, "presets": [preset("A"), {"device": 2162689}] })
        .to_string();
    json!({
        "version": 2, "schema": "L6Setlist", "meta": { "name": "Live" }, "encoding": "Base64",
        "compression": { "type": "zlib", "crc32": crc32(raw.as_bytes()), "decompressed_size": raw.len() },
        "encoded_data": base64::engine::general_purpose::STANDARD.encode(deflate(raw.as_bytes())),
    })
    .to_string()
    .into_bytes()
}

fn backup_file() -> Vec<u8> {
    let zipped = |tag: &[u8; 4], raw: Vec<u8>| Block {
        tag: *tag,
        compressed: true,
        raw_len: raw.len() as u64,
        stored: deflate(&raw),
    };
    let setlist = |name: &str| {
        json!({ "version": 2, "schema": "L6Setlist",
                "data": { "meta": { "name": name }, "presets": [preset(name), preset("Other")] } })
        .to_string()
        .into_bytes()
    };
    Container {
        version: 1,
        blocks: vec![
            Block {
                tag: *b"IDXH",
                compressed: false,
                raw_len: 24,
                stored: vec![7; 24],
            },
            zipped(b"BOLG", b"{\"global\":1}".to_vec()),
            zipped(b"10LS", setlist("Second")),
            zipped(b"00LS", setlist("First")),
        ],
    }
    .encode()
}

fn open(bytes: &[u8]) -> Document {
    Document::from_bytes(bytes, Path::new("/nowhere/source")).unwrap()
}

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
    assert_eq!(get("/tone/dsp0/block2"), None);
    assert_eq!(
        get("/tone/snapshot0/blocks/dsp0"),
        Some(json!({ "block0": true, "block1": true }))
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
        Some(json!({ "block1": { "@fs_index": 2 } }))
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
