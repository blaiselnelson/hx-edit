//! Made-up Helix files, and a made-up HX Edit, for the tests.
//!
//! Nothing here comes from Line 6 or from anyone's presets. The model names,
//! ranges and costs are invented; only the shape of the files is real.

#![allow(dead_code)] // Each test file uses only some of this.

use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use hx_catalog::{Block, Container};
use rigkeeper_core::catalog::Catalog;
use rigkeeper_core::document::{crc32, Document};
use rigkeeper_core::edit::block_number;
use serde_json::{json, Value};

pub const HELIX_FLOOR: u64 = 0x0021_0001;
pub const HX_STOMP: u64 = 0x0021_0006;

// ----------------------------------------------------------------- presets

fn block(model: &str, position: i64, row: i64) -> Value {
    json!({ "@model": model, "@enabled": true, "@no_snapshot_bypass": false, "@type": 0,
            "@path": row, "@position": position, "Mix": 0.10000000149011612, "Unknown": {"a": [1, 2.5]} })
}

/// A split path holding a drive, an amp with a cab, and a delay on the lower
/// row that a pedal, a footswitch and the second snapshot all control.
pub fn preset(name: &str) -> Value {
    let states =
        json!({ "dsp0": { "block0": true, "block1": false, "block2": true, "block3": true } });
    let mut drive = block("TestDrive", 0, 0);
    drive["Gain"] = json!(0.25);
    let mut amp = block("TestAmp", 1, 0);
    amp["@cab"] = json!("cab0");
    let mut second = block("TestAmp", 6, 0);
    second["@cab"] = json!("cab1");
    json!({
        "meta": { "name": name, "build_sha": "x" },
        "device": HELIX_FLOOR,
        "tone": {
            "dsp0": {
                "inputA": { "@input": 1, "@model": "TestInput" },
                "block0": drive, "block1": amp, "block2": block("TestDelay", 3, 1), "block3": second,
                "split": { "@position": 2 }, "join": { "@position": 5 },
                "cab0": { "@model": "TestCab", "Level": 1 }, "cab1": { "@model": "TestCab", "Level": 2 },
                "outputA": { "@output": 1 }
            },
            "dsp1": {},
            "global": { "@topology0": "SABJ", "@topology1": "A", "@current_snapshot": 0,
                        "@tempo": 120, "@cursor_group": "block2" },
            "snapshot0": { "@name": "ONE", "@tempo": 120, "blocks": states },
            "snapshot1": { "@name": "TWO", "@tempo": 90, "blocks": states,
                "controllers": { "dsp0": { "block2": { "Mix": { "@value": 0.5 } },
                                           "cab1": { "Level": { "@value": 3 } } } } },
            "controller": { "dsp0": { "block2": { "Mix": { "@controller": 19 } } } },
            "footswitch": { "dsp0": { "block1": { "@fs_index": 1 },
                                      "block2": { "@fs_index": 2, "@fs_label": "Test Delay" } } }
        },
        "device_version": 58720256
    })
}

pub fn empty_slot() -> Value {
    json!({ "device": HELIX_FLOOR })
}

/// Every name that snapshots, controllers, footswitches and amps use must
/// belong to a node that exists, and block numbers must have no gap.
pub fn check_references(preset: &Value) {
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
        let nodes = tone[path].as_object().unwrap();
        for holder in &holders {
            for (key, _) in holder
                .get(path)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                assert!(nodes.contains_key(key), "{key} is named but missing");
            }
        }
        for node in nodes.values() {
            if let Some(cab) = node.get("@cab").and_then(Value::as_str) {
                assert!(nodes.contains_key(cab), "{cab} is named but missing");
            }
        }
        let count = nodes.keys().filter(|k| block_number(k).is_some()).count();
        assert!(
            (0..count).all(|n| nodes.contains_key(&format!("block{n}"))),
            "a gap in the numbers"
        );
    }
}

// ------------------------------------------------------------------- files

pub fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(bytes).unwrap();
    z.finish().unwrap()
}

pub fn preset_file(preset: &Value) -> Vec<u8> {
    json!({ "version": 6, "schema": "L6Preset", "data": preset,
            "meta": { "original": 0, "pbn": 0, "premium": 0 }, "later": ["kept"] })
    .to_string()
    .into_bytes()
}

/// A setlist file around exactly this inner JSON text.
pub fn setlist_file_of(raw: &str) -> Vec<u8> {
    json!({
        "version": 2, "schema": "L6Setlist", "meta": { "name": "Live" }, "encoding": "Base64",
        "compression": { "type": "zlib", "crc32": crc32(raw.as_bytes()), "decompressed_size": raw.len() },
        "encoded_data": base64::engine::general_purpose::STANDARD.encode(deflate(raw.as_bytes())),
        "later": ["kept"],
    })
    .to_string()
    .into_bytes()
}

pub fn setlist_file() -> Vec<u8> {
    let presets = [preset("A"), empty_slot(), preset("C")];
    setlist_file_of(&json!({ "meta": { "name": "Live" }, "presets": presets }).to_string())
}

/// A backup as a Helix Floor writes it, with its second setlist stored first.
pub fn backup_file() -> Vec<u8> {
    let zipped = |tag: &[u8; 4], raw: Vec<u8>| Block {
        tag: *tag,
        compressed: true,
        raw_len: raw.len() as u64,
        stored: deflate(&raw),
    };
    let setlist = |name: &str| {
        json!({ "version": 2, "schema": "L6Setlist",
                "data": { "meta": { "name": name }, "presets": [preset(name), preset("Other"), empty_slot()] } })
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

pub fn open(bytes: &[u8]) -> Document {
    Document::from_bytes(bytes, Path::new("/nowhere/source")).unwrap()
}

pub fn presets_in(doc: &Document) -> Vec<Vec<Value>> {
    doc.setlists.iter().map(|s| s.presets.clone()).collect()
}

// ----------------------------------------------------------------- HX Edit

fn param(id: &str, name: &str, kind: u8, range: [f64; 3], display: Option<&str>) -> Value {
    let [min, max, default] = range;
    let mut out = json!({ "symbolicID": id, "name": name, "valueType": kind,
                          "min": min, "max": max, "default": default });
    if let Some(display) = display {
        out["displayType"] = json!(display);
    }
    out
}

/// Write a folder with the data files HX Edit has, holding invented models.
/// Returns the path a person would choose: the app itself.
pub fn hx_edit(parent: &Path) -> PathBuf {
    let app = parent.join("HX Edit.app");
    let dir = app.join("Contents/Resources");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, value: Value| {
        std::fs::write(dir.join(name), value.to_string()).unwrap();
    };
    let level = || param("Level", "Level", 1, [-60.0, 12.0, 0.0], None);
    let knob =
        |id: &str, name: &str, default| param(id, name, 1, [0.0, 1.0, default], Some("knob"));
    let trails = || param("@trails", "Trails", 2, [0.0, 1.0, 0.0], None);
    let mut mix = knob("Mix", "Mix", 0.5);
    mix["default_stereo"] = json!(0.25);
    write(
        "distortion.models",
        json!([
            { "symbolicID": "TestDrive", "name": "Test Drive", "category": 1, "mono": true, "load": 5.0,
              "params": [knob("Gain", "Gain", 0.5), knob("Mix", "Mix", 1.0), level(),
                         param("Mode", "Mode", 0, [0.0, 2.0, 0.0], Some("mode")),
                         param("Bright", "Bright", 2, [0.0, 1.0, 0.0], None)] },
            { "symbolicID": "TestHeavy", "name": "Test Heavy", "category": 1, "mono": true, "load": 30.0,
              "params": [knob("Gain", "Gain", 0.5)] },
            { "symbolicID": "TestElsewhere", "name": "Not On Floor", "category": 1, "mono": true, "load": 1.0,
              "devices": [{ "id": HX_STOMP }], "params": [] },
        ]),
    );
    write(
        "delay.models",
        json!([
            { "symbolicID": "TestDelay", "name": "Test Delay", "category": 7, "mono": true, "stereo": true,
              "load": 4.0, "load_stereo": 8.0,
              "params": [param("Time", "Time", 1, [0.0, 2.0, 0.5], None), mix, trails()] },
            { "symbolicID": "TestEcho", "name": "Test Echo", "category": 7, "mono": true, "stereo": true,
              "load": 4.0, "load_stereo": 8.0,
              "params": [knob("Mix", "Mix", 0.75), knob("Age", "Age", 0.5), trails()] },
        ]),
    );
    write(
        "amp.models",
        json!([{ "symbolicID": "TestAmp", "name": "Test Amp", "category": 11, "mono": true, "load": 20.0,
                 "params": [knob("Drive", "Drive", 0.5), knob("Mix", "Mix", 0.5)] }]),
    );
    write(
        "cab.models",
        json!([{ "symbolicID": "TestCab", "name": "Test Cab", "category": 13, "mono": true, "load": 5.0,
                 "params": [level()] }]),
    );
    let listed = |ids: &[&str]| -> Value { ids.iter().map(|id| json!({ "id": id })).collect() };
    write(
        "HX_ModelCatalog.json",
        json!({ "categories": [
            { "id": 1, "name": "Dirt", "models": listed(&["TestDrive", "TestHeavy", "TestElsewhere"]) },
            { "id": 7, "name": "Echoes", "models": listed(&["TestDelay", "TestEcho"]) },
            { "id": 11, "name": "Amps", "models": listed(&["TestAmp"]) },
            { "id": 13, "name": "Cabs", "subcategories": [
                { "name": "Single", "models": listed(&["TestCab"]) } ] },
        ] }),
    );
    write(
        "HelixControls.json",
        json!({ "knob": { "dspToDisplayScale": 10.0, "format": "%.1f" },
                "mode": { "format": ["Low", "Middle", "High"] } }),
    );
    write(
        "Helix.sym",
        json!([{ "symbol": "TestDrive", "parameters": ["Gain"] }]),
    );
    app
}

pub fn catalog(dir: &Path) -> Catalog {
    rigkeeper_core::catalog::import(&hx_edit(dir), &dir.join("imported")).unwrap()
}

/// The same "random" numbers every time, so a failure can be run again.
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % below
    }
}
