//! Opening and saving the three files HX Edit writes.
//!
//! - `.hlx`: one preset, as JSON.
//! - `.hls`: one setlist. A JSON wrapper around base64 of zlib of JSON.
//! - `.hxb`: a whole-device backup. An `AF6L` container of zlib blocks.
//!
//! Anything not understood is kept and written back. In a backup, a block
//! that was not edited keeps its exact bytes.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use hx_catalog::{Block, Container};
use serde_json::{json, Value};

use crate::{invalid, io, Result};

const MAX_FILE: u64 = 256 * 1024 * 1024;
const MAX_SETLIST: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Preset,
    Setlist,
    Backup,
    /// A folder this app read straight from a Helix. The presets shown are a
    /// conversion that leaves out some details, so they are never saved.
    DeviceCopy,
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Kind::Preset => "hlx",
            Kind::Setlist => "hls",
            Kind::Backup => "hxb",
            Kind::DeviceCopy => "hxbundle",
        }
    }
}

pub struct Setlist {
    pub name: String,
    /// Each preset is `{ meta, device, tone, device_version }`.
    pub presets: Vec<Value>,
}

/// What surrounds the presets in the file, kept for writing it back.
enum Envelope {
    /// The file with its `data` taken out.
    Preset(Value),
    /// The wrapper, and the inner JSON with its `presets` taken out.
    Setlist {
        wrapper: Value,
        inner: Value,
    },
    Backup {
        container: Container,
        /// For each setlist: its block, and the block's JSON without presets.
        blocks: Vec<(usize, Value)>,
        original: Vec<Vec<Value>>,
    },
    None,
}

pub struct Document {
    pub kind: Kind,
    /// The file this came from. It is never written to.
    pub source: PathBuf,
    pub setlists: Vec<Setlist>,
    pub notes: Vec<String>,
    envelope: Envelope,
}

pub fn preset_name(preset: &Value) -> &str {
    preset
        .pointer("/meta/name")
        .and_then(Value::as_str)
        .unwrap_or("")
}

pub fn is_empty(preset: &Value) -> bool {
    preset
        .get("tone")
        .and_then(Value::as_object)
        .is_none_or(|t| t.is_empty())
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn parse(bytes: &[u8], what: &str) -> Result<Value> {
    serde_json::from_slice(bytes).or_else(|e| invalid(format!("{what} is not valid JSON: {e}")))
}

fn take_presets(holder: &mut Value) -> Result<Vec<Value>> {
    match holder.get_mut("presets").map(Value::take) {
        Some(Value::Array(presets)) if presets.iter().all(Value::is_object) => Ok(presets),
        _ => invalid("This file has no list of presets."),
    }
}

fn deflate(bytes: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(bytes).expect("writing to memory");
    z.finish().expect("writing to memory")
}

fn pretty(value: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(value).expect("JSON values always serialise")
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    let what = || format!("Could not read {}", path.display());
    let file = std::fs::File::open(path).map_err(io(what()))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(io(what()))?;
    if bytes.len() as u64 > MAX_FILE {
        return invalid("This file is too large to be a Helix file.");
    }
    Ok(bytes)
}

impl Document {
    pub fn open(path: &Path) -> Result<Document> {
        Document::from_bytes(&read_file(path)?, path)
    }

    /// The format is decided by content, not by the file's extension.
    pub fn from_bytes(bytes: &[u8], source: &Path) -> Result<Document> {
        if bytes.starts_with(b"AF6L") {
            return Document::backup(bytes, source);
        }
        let root = parse(bytes, "This file")?;
        match root.get("schema").and_then(Value::as_str) {
            Some("L6Setlist") => Document::setlist(root, source),
            Some("L6Preset") => Document::preset(root, source),
            None if root.pointer("/data/tone").is_some() => Document::preset(root, source),
            Some(other) => invalid(format!(
                "This is a \"{other}\" file. Patchwright opens .hlx, .hls and .hxb files."
            )),
            None => invalid("This is not a Helix preset, setlist or backup."),
        }
    }

    fn preset(mut root: Value, source: &Path) -> Result<Document> {
        let data = root.get_mut("data").map(Value::take).unwrap_or_default();
        if !data.get("tone").is_some_and(Value::is_object) {
            return invalid("This preset file has no tone in it.");
        }
        Ok(Document {
            kind: Kind::Preset,
            source: source.into(),
            setlists: vec![Setlist {
                name: String::new(),
                presets: vec![data],
            }],
            notes: vec![],
            envelope: Envelope::Preset(root),
        })
    }

    fn setlist(wrapper: Value, source: &Path) -> Result<Document> {
        let raw = unwrap_setlist(&wrapper)?;
        let mut inner = parse(&raw, "The setlist inside this file")?;
        let presets = take_presets(&mut inner)?;
        let name = inner
            .pointer("/meta/name")
            .or_else(|| wrapper.pointer("/meta/name"))
            .and_then(Value::as_str)
            .unwrap_or("Setlist")
            .to_owned();
        Ok(Document {
            kind: Kind::Setlist,
            source: source.into(),
            setlists: vec![Setlist { name, presets }],
            notes: vec![],
            envelope: Envelope::Setlist { wrapper, inner },
        })
    }

    fn backup(bytes: &[u8], source: &Path) -> Result<Document> {
        let container = Container::parse(bytes)?;
        if container.version != 1 {
            return invalid(format!(
                "This backup uses format version {}, which Patchwright does not know.",
                container.version
            ));
        }
        let mut found: Vec<(u32, usize, Value, Setlist)> = Vec::new();
        for (at, block) in container.blocks.iter().enumerate() {
            let Some(number) = setlist_number(&block.tag) else {
                continue;
            };
            if found.iter().any(|(n, ..)| *n == number) {
                return invalid("This backup holds the same setlist twice.");
            }
            let mut json = parse(&block.decompress()?, "A setlist in this backup")?;
            let Some(data) = json.get_mut("data") else {
                return invalid("A setlist in this backup has no presets.");
            };
            let presets = take_presets(data)?;
            let name = json
                .pointer("/data/meta/name")
                .or_else(|| json.pointer("/meta/name"))
                .and_then(Value::as_str)
                .map_or_else(|| format!("Setlist {}", number + 1), str::to_owned);
            found.push((number, at, json, Setlist { name, presets }));
        }
        if found.is_empty() {
            return invalid("This backup has no setlists in it.");
        }
        found.sort_by_key(|(number, ..)| *number);
        let mut blocks = Vec::new();
        let mut setlists = Vec::new();
        for (_, at, json, setlist) in found {
            blocks.push((at, json));
            setlists.push(setlist);
        }
        let original = setlists.iter().map(|s| s.presets.clone()).collect();
        Ok(Document {
            kind: Kind::Backup,
            source: source.into(),
            setlists,
            notes: vec![],
            envelope: Envelope::Backup {
                container,
                blocks,
                original,
            },
        })
    }

    pub fn device_copy(source: &Path, setlists: Vec<Setlist>, notes: Vec<String>) -> Document {
        Document {
            kind: Kind::DeviceCopy,
            source: source.into(),
            setlists,
            notes,
            envelope: Envelope::None,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        match &self.envelope {
            Envelope::Preset(root) => {
                let mut root = root.clone();
                root["data"] = self.setlists[0].presets[0].clone();
                Ok(pretty(&root))
            }
            Envelope::Setlist { wrapper, inner } => {
                let mut inner = inner.clone();
                inner["presets"] = Value::Array(self.setlists[0].presets.clone());
                let raw = pretty(&inner);
                let mut wrapper = wrapper.clone();
                wrapper["encoded_data"] =
                    json!(base64::engine::general_purpose::STANDARD.encode(deflate(&raw)));
                wrapper["compression"]["decompressed_size"] = json!(raw.len());
                wrapper["compression"]["crc32"] = json!(crc32(&raw));
                Ok(pretty(&wrapper))
            }
            Envelope::Backup {
                container,
                blocks,
                original,
            } => {
                let mut out = Container {
                    version: container.version,
                    blocks: container
                        .blocks
                        .iter()
                        .map(|b| Block {
                            tag: b.tag,
                            compressed: b.compressed,
                            raw_len: b.raw_len,
                            stored: b.stored.clone(),
                        })
                        .collect(),
                };
                for ((at, json), (setlist, before)) in
                    blocks.iter().zip(self.setlists.iter().zip(original))
                {
                    if &setlist.presets == before {
                        continue;
                    }
                    let mut json = json.clone();
                    json["data"]["presets"] = Value::Array(setlist.presets.clone());
                    let raw = pretty(&json);
                    let block = &mut out.blocks[*at];
                    block.raw_len = raw.len() as u64;
                    block.stored = if block.compressed { deflate(&raw) } else { raw };
                }
                Ok(out.encode())
            }
            Envelope::None => invalid(
                "Presets read from the Helix can be viewed here but not saved as HX Edit files, \
                 because the conversion leaves out some settings.",
            ),
        }
    }

    /// Save to `path`, after checking that what would be written reads back
    /// as exactly the presets in memory. Refuses to replace the source file.
    pub fn save(&self, path: &Path) -> Result<()> {
        if same_file(path, &self.source) {
            return invalid(
                "Choose a different name. Patchwright never changes the file you opened.",
            );
        }
        write_checked(path, &self.encode()?, &self.setlists)
    }
}

/// One preset wrapped as a `.hlx` file.
pub fn encode_preset(preset: &Value) -> Vec<u8> {
    pretty(&json!({
        "data": preset,
        "meta": { "original": 0, "pbn": 0, "premium": 0 },
        "schema": "L6Preset",
        "version": 6,
    }))
}

pub fn save_preset(path: &Path, preset: &Value) -> Result<()> {
    let expected = [Setlist {
        name: String::new(),
        presets: vec![preset.clone()],
    }];
    write_checked(path, &encode_preset(preset), &expected)
}

fn write_checked(path: &Path, bytes: &[u8], expected: &[Setlist]) -> Result<()> {
    let back = Document::from_bytes(bytes, path)?;
    let same = back.setlists.len() == expected.len()
        && back
            .setlists
            .iter()
            .zip(expected)
            .all(|(a, b)| a.presets == b.presets);
    if !same {
        return invalid("The file did not read back correctly, so nothing was saved.");
    }
    let what = || format!("Could not save {}", path.display());
    let mut file = atomic_write_file::AtomicWriteFile::open(path).map_err(io(what()))?;
    file.write_all(bytes).map_err(io(what()))?;
    file.commit().map_err(io(what()))
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn unwrap_setlist(wrapper: &Value) -> Result<Vec<u8>> {
    let Some(text) = wrapper.get("encoded_data").and_then(Value::as_str) else {
        return invalid("This setlist file has no presets in it.");
    };
    let text: String = text.split_ascii_whitespace().collect();
    let packed = base64::engine::general_purpose::STANDARD
        .decode(text)
        .or_else(|_| invalid("This setlist file is damaged (bad base64)."))?;
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&packed[..])
        .take(MAX_SETLIST + 1)
        .read_to_end(&mut raw)
        .or_else(|_| invalid("This setlist file is damaged (it does not decompress)."))?;
    if raw.len() as u64 > MAX_SETLIST {
        return invalid("This setlist is too large to be real.");
    }
    let stated = |key: &str| {
        wrapper
            .pointer(&format!("/compression/{key}"))
            .and_then(Value::as_u64)
    };
    if stated("decompressed_size").is_some_and(|n| n != raw.len() as u64)
        || stated("crc32").is_some_and(|n| n != u64::from(crc32(&raw)))
    {
        return invalid("This setlist file is damaged (its checksum does not match).");
    }
    Ok(raw)
}

/// `SL03` or, as a Helix Floor stores it, `30LS`.
fn setlist_number(tag: &[u8; 4]) -> Option<u32> {
    let digits = match tag {
        [b'S', b'L', a, b] => [*a, *b],
        [b, a, b'L', b'S'] => [*a, *b],
        _ => return None,
    };
    std::str::from_utf8(&digits).ok()?.parse().ok()
}
