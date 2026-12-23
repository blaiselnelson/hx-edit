//! Backing up a Helix, with a pretend one on the other end of the cable.
//!
//! The pretend Helix answers as TonePush's notes say a Helix Floor does.
//! These tests show what Rigkeeper does with those answers. They cannot show
//! that a real Helix gives them.

mod common;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hx_proto::frame::{ChannelHeader, MSG_ACK, MSG_DATA};
use hx_proto::msgpack::{Encoder, Value};
use hx_proto::rpc::{key, op, Message, StreamReader};
use hx_proto::{msgmap, ChannelId, Frame, HELIX_FLOOR};
use hx_usb::backup::{self, Manifest};
use hx_usb::{Session, Wire};
use rigkeeper_core::app::App;
use rigkeeper_core::device::{capture, Progress};
use rigkeeper_core::Result;
use serde_json::json;

/// Presets made by TonePush's own generator.
const RIG: &[u8] =
    include_bytes!("../../../vendor/hx-proto/tests/fixtures/gen-04-full-rig.hxpreset");
const DRIVE: &[u8] =
    include_bytes!("../../../vendor/hx-proto/tests/fixtures/gen-02-one-drive.hxpreset");
const SNAPSHOTS: &[u8] =
    include_bytes!("../../../vendor/hx-proto/tests/fixtures/gen-08-snapshots.hxpreset");

/// Requests that only read, plus the three that open and close an exchange.
const READS: [i64; 12] = [
    op::LIST_SETLISTS,
    op::LIST_PRESETS,
    op::FETCH_PRESET,
    op::READ_PRESET,
    op::PRESET_INFO,
    op::FETCH_OBJECT,
    op::LIST_IRS,
    op::IR_DESCRIPTOR,
    op::IR_SAMPLES,
    op::BEGIN,
    op::END,
    op::READY,
];

struct Helix {
    /// Each setlist's name and slots: the listed name, and the document.
    setlists: Vec<(&'static str, Vec<(&'static str, Option<Vec<u8>>)>)>,
    irs: BTreeMap<i64, (&'static str, Vec<f32>)>,
    /// Settings it knows. It refuses the rest.
    settings: BTreeMap<i64, Value>,
    /// Pull the cable out when this is asked for.
    fails_at: Option<i64>,
    asked: Vec<i64>,
    outbox: VecDeque<Vec<u8>>,
    inbox: BTreeMap<u16, StreamReader>,
    taken: BTreeMap<u16, u32>,
    seq: BTreeMap<u16, u16>,
    unplugged: bool,
}

impl Helix {
    fn new() -> Arc<Mutex<Helix>> {
        let slot = |name, bytes: &[u8]| (name, Some(bytes.to_vec()));
        Arc::new(Mutex::new(Helix {
            setlists: vec![
                ("FIRST", vec![slot("Rig", RIG), ("New Preset", None)]),
                (
                    "SECOND",
                    vec![("New Preset", None), slot("A/B: Lead", DRIVE)],
                ),
                ("THIRD", vec![slot("Snaps", SNAPSHOTS), slot("Rig", RIG)]),
            ],
            irs: BTreeMap::from([(3, ("My Cab", vec![1.0, -0.5, 0.25]))]),
            settings: BTreeMap::from([
                (16, Value::F32(120.0)),
                (40, Value::Bool(true)),
                (203, Value::Int(2)),
            ]),
            fails_at: None,
            asked: vec![],
            outbox: VecDeque::new(),
            inbox: BTreeMap::new(),
            taken: BTreeMap::new(),
            seq: BTreeMap::new(),
            unplugged: false,
        }))
    }

    /// Status and result. 255 is a refusal.
    fn answer(&self, opcode: i64, args: &Value) -> (i64, Value) {
        let number = |k| args.get(k).and_then(Value::as_i64).unwrap_or(-1);
        let refused = (255, msgmap! { key::ERROR_CODE => Value::Int(-3) });
        let list = |items: Vec<Value>| (0, Value::Array(items));
        match opcode {
            op::PRESET_INFO => (
                0,
                msgmap! {
                    key::SETLIST => Value::Int(0),
                    key::PRESET_INDEX => Value::Int(0),
                    key::NAME => Value::Str("Rig".into()),
                },
            ),
            op::READ_PRESET => (0, Value::Bin(RIG.to_vec(), 2)),
            op::LIST_SETLISTS => list(
                (0i64..)
                    .zip(&self.setlists)
                    .map(|(n, (name, _))| msgmap! { n => Value::Str((*name).into()) })
                    .collect(),
            ),
            op::LIST_PRESETS => list(
                (0i64..)
                    .zip(&self.setlists[number(key::SETLIST) as usize].1)
                    .map(|(n, (name, _))| {
                        msgmap! { n => msgmap! { key::NAME => Value::Str((*name).into()) } }
                    })
                    .collect(),
            ),
            op::FETCH_PRESET => {
                let slots = &self.setlists[number(key::SETLIST) as usize].1;
                match &slots[number(key::PRESET_INDEX) as usize].1 {
                    Some(bytes) => (0, Value::Bin(bytes.clone(), 2)),
                    None => (0, Value::Nil),
                }
            }
            op::FETCH_OBJECT => match self.settings.get(&number(key::OBJECT_ID)) {
                Some(value) => (0, msgmap! { key::VALUE => value.clone() }),
                None => refused,
            },
            op::LIST_IRS => list(
                self.irs
                    .iter()
                    .map(|(slot, (name, _))| {
                        msgmap! {
                            key::IR_SLOT => Value::Int(*slot),
                            key::NAME => Value::Str((*name).into()),
                        }
                    })
                    .collect(),
            ),
            op::IR_DESCRIPTOR => match self.irs.get(&number(key::IR_SLOT)) {
                Some((name, _)) => (
                    0,
                    msgmap! {
                        key::IR_SLOT => Value::Int(number(key::IR_SLOT)),
                        key::IR_CHECKSUM => Value::UInt(77),
                        key::NAME => Value::Str((*name).into()),
                    },
                ),
                None => refused,
            },
            op::IR_SAMPLES => match self.irs.get(&number(key::IR_SLOT)) {
                Some((_, samples)) => {
                    let bytes = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                    (0, Value::Bin(bytes, 2))
                }
                None => refused,
            },
            op::BEGIN | op::END | op::READY => (0, Value::Nil),
            _ => refused,
        }
    }

    /// Queue a frame for the host: a message, or an acknowledgement alone.
    fn send(&mut self, node: u16, body: Option<Vec<u8>>) {
        let seq = self.seq.entry(node).or_insert(0);
        let mut payload = Vec::new();
        ChannelHeader {
            seq: *seq,
            msg_type: if body.is_some() { MSG_DATA } else { MSG_ACK },
            ack: 0x200 + self.taken.get(&node).copied().unwrap_or(0),
        }
        .encode_into(&mut payload);
        *seq = seq.wrapping_add(1);
        if let Some(body) = body {
            payload.extend_from_slice(&[0; 4]);
            payload.extend_from_slice(&(body.len() as u32).to_le_bytes());
            payload.extend_from_slice(&body);
        }
        let channel = ChannelId::ALL.iter().find(|c| c.device == node).unwrap();
        let frame = Frame::new(channel.host, node, payload);
        self.outbox.push_back(frame.encode().unwrap());
    }

    fn receive(&mut self, bytes: &[u8]) {
        let frame = Frame::decode(bytes).expect("a whole frame");
        let (header, rest) = ChannelHeader::decode(&frame.payload).expect("a channel header");
        if !header.has_data() || rest.is_empty() {
            return;
        }
        let node = frame.dst;
        *self.taken.entry(node).or_insert(0) += rest.len() as u32;
        let reader = self.inbox.entry(node).or_default();
        reader.push(rest);
        let messages = reader.take_messages().expect("a readable stream");
        if messages.is_empty() {
            self.send(node, None);
        }
        for message in messages {
            let Ok(Message::Request { txn, opcode, args }) = Message::try_from_value(message.body)
            else {
                continue;
            };
            self.asked.push(opcode);
            if self.fails_at == Some(opcode) {
                self.unplugged = true;
                return;
            }
            let (status, result) = self.answer(opcode, &args);
            let reply = Message::Response {
                txn,
                status,
                result,
            };
            self.send(node, Some(Encoder::encode(&reply.to_value())));
        }
    }
}

struct Cable(Arc<Mutex<Helix>>);

impl Wire for Cable {
    fn send(&mut self, bytes: &[u8]) -> hx_usb::Result<()> {
        self.0.lock().unwrap().receive(bytes);
        Ok(())
    }

    fn recv(&mut self, _: Duration) -> hx_usb::Result<Vec<u8>> {
        let mut helix = self.0.lock().unwrap();
        if helix.unplugged {
            return Err(hx_usb::Error::Usb("device disconnected".into()));
        }
        helix
            .outbox
            .pop_front()
            .ok_or_else(|| hx_usb::Error::Usb("read timed out".into()))
    }
}

fn back_up(
    helix: &Arc<Mutex<Helix>>,
    parent: &Path,
    cancelled: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<(PathBuf, Manifest)> {
    let mut session = Session::replaying(Box::new(Cable(helix.clone())), HELIX_FLOOR)?;
    let result = capture(&mut session, parent, cancelled, progress);
    drop(session); // Closing sends a last few frames, which count too.
    result
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            found.extend(files_under(&entry.path()));
        }
        found.push(entry.path());
    }
    found
}

#[test]
fn a_backup_holds_everything_and_only_reads() {
    let helix = Helix::new();
    let dir = tempfile::tempdir().unwrap();
    let mut steps = Vec::new();
    let (path, manifest) = back_up(&helix, dir.path(), &AtomicBool::new(false), |p| {
        steps.push((p.done, p.total, p.label));
    })
    .unwrap();

    assert_eq!(manifest.device, "Helix Floor");
    assert_eq!(manifest.setlists, ["FIRST", "SECOND", "THIRD"]);
    let names: Vec<Vec<String>> = manifest.setlist_presets().map(<[_]>::to_vec).collect();
    assert_eq!(
        names,
        [["Rig", ""], ["", "A/B: Lead"], ["Snaps", "Rig"]],
        "empty slots have no name"
    );
    for (setlist, slot, bytes) in [(0, 0, RIG), (1, 1, DRIVE), (2, 0, SNAPSHOTS), (2, 1, RIG)] {
        let file = &backup::setlist_slot_files(&path, setlist)[&slot];
        assert_eq!(
            std::fs::read(file).unwrap(),
            bytes,
            "setlist {setlist}, slot {slot}"
        );
    }
    assert!(backup::setlist_slot_files(&path, 0).get(&1).is_none());

    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path.join("globals.json")).unwrap()).unwrap();
    assert_eq!(settings, json!({ "16": 120.0, "40": true, "203": 2 }));
    assert_eq!(
        manifest.irs,
        BTreeMap::from([("3".into(), "My Cab".into())])
    );
    let samples: Vec<u8> = [1.0f32, -0.5, 0.25]
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    assert_eq!(
        std::fs::read(path.join("irs/03 My Cab.f32")).unwrap(),
        samples
    );

    assert_eq!(steps.first().unwrap(), &(0, 6, "Preset Rig".to_owned()));
    assert_eq!(steps.last().unwrap(), &(1, 1, "Finished".to_owned()));

    let asked = &helix.lock().unwrap().asked;
    assert!(asked.len() > 256);
    let other: Vec<_> = asked.iter().filter(|o| !READS.contains(o)).collect();
    assert!(other.is_empty(), "requests that are not reads: {other:?}");
}

/// Half a backup must never be left looking like a whole one.
#[test]
fn a_backup_that_is_stopped_or_cut_off_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    for fails_at in [op::FETCH_PRESET, op::FETCH_OBJECT, op::IR_SAMPLES] {
        let helix = Helix::new();
        helix.lock().unwrap().fails_at = Some(fails_at);
        assert!(back_up(&helix, dir.path(), &AtomicBool::new(false), |_| ()).is_err());
        assert_eq!(
            files_under(dir.path()),
            [PathBuf::new(); 0],
            "cut off at {fails_at}"
        );
    }

    let helix = Helix::new();
    let cancelled = AtomicBool::new(false);
    let result = back_up(&helix, dir.path(), &cancelled, |p| {
        cancelled.store(p.done == 3, Ordering::SeqCst);
    });
    assert!(result.is_err());
    assert_eq!(files_under(dir.path()), [PathBuf::new(); 0], "stopped");
    let fetched = |helix: &Helix| {
        let presets = helix.asked.iter().filter(|o| **o == op::FETCH_PRESET);
        presets.count()
    };
    assert_eq!(fetched(&helix.lock().unwrap()), 3, "it stopped when asked");
}

/// A preset in a form Rigkeeper can't read is still the person's sound.
#[test]
fn a_preset_it_cannot_read_is_kept_as_it_is() {
    let helix = Helix::new();
    let strange = b"something from newer firmware".to_vec();
    helix.lock().unwrap().setlists[0].1[1] = ("Future", Some(strange.clone()));
    let dir = tempfile::tempdir().unwrap();
    let (path, manifest) = back_up(&helix, dir.path(), &AtomicBool::new(false), |_| ()).unwrap();
    assert_eq!(manifest.presets, ["Rig", "Future"]);
    let file = &backup::setlist_slot_files(&path, 0)[&1];
    assert_eq!(std::fs::read(file).unwrap(), strange);
    assert_eq!(backup::unreadable(&path), [(0, 1)]);

    let mut app = App::new(dir.path().join("data"));
    let mut run = |command: serde_json::Value| app.run(serde_json::from_value(command).unwrap());
    run(json!({ "cmd": "importHxEdit", "path": common::hx_edit(dir.path()) })).unwrap();
    let state = run(json!({ "cmd": "open", "path": path })).unwrap();
    assert_eq!(
        state["document"]["notes"],
        json!(["1 presets are saved in this backup but cannot be shown."])
    );
}

/// What is shown is a conversion that leaves things out, so it must never
/// be saved as if it were the original.
#[test]
fn a_device_backup_can_be_looked_at_but_not_edited_or_saved() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = back_up(&Helix::new(), dir.path(), &AtomicBool::new(false), |_| ()).unwrap();
    let before = files_under(&path);

    let mut app = App::new(dir.path().join("data"));
    let mut run = |command: serde_json::Value| app.run(serde_json::from_value(command).unwrap());
    assert!(
        run(json!({ "cmd": "open", "path": path })).is_err(),
        "needs HX Edit's data"
    );
    run(json!({ "cmd": "importHxEdit", "path": common::hx_edit(dir.path()) })).unwrap();
    let state = run(json!({ "cmd": "open", "path": path })).unwrap();
    let setlists = &state["document"]["setlists"];
    assert_eq!(state["document"]["kind"], "DeviceCopy");
    assert_eq!(setlists[1]["name"], "SECOND");
    assert_eq!(setlists[1]["presets"][1]["name"], "A/B: Lead");
    assert_eq!(setlists[0]["presets"][1]["empty"], true);

    let slot = json!({ "setlist": 0, "preset": 0 });
    let target = dir.path().join("out");
    for command in [
        json!({ "cmd": "edit", "slot": slot, "snapshot": 0, "change": { "do": "rename", "name": "X" } }),
        json!({ "cmd": "swap", "slot": slot, "with": { "setlist": 1, "preset": 1 } }),
        json!({ "cmd": "save", "path": target }),
        json!({ "cmd": "exportPreset", "slot": slot, "path": target }),
    ] {
        assert!(run(command.clone()).is_err(), "{command}");
    }
    assert!(!target.exists());
    assert_eq!(files_under(&path), before);
}
