//! The app's state and the commands the window sends it.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::catalog::{self, Catalog};
use crate::document::{self, Document, Kind};
use crate::edit::{self, At, Cell};
use crate::{device, invalid, view, Result};

const UNDO_STEPS: usize = 200;
/// The folder that holds what was copied from HX Edit.
pub const DATA: &str = "hx-edit-data";

/// The presets a change touched, as they were before it.
struct Step {
    label: String,
    presets: Vec<(usize, usize, Value)>,
}

pub struct App {
    data: PathBuf,
    catalog: Option<Catalog>,
    doc: Option<Document>,
    saved_as: Option<PathBuf>,
    dirty: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    copied: Option<Value>,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
pub struct Slot {
    setlist: usize,
    preset: usize,
}

#[derive(Deserialize)]
struct Place {
    path: usize,
    node: String,
}

/// One change to a preset, as the window describes it.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
enum Change {
    Rename {
        name: String,
    },
    RenameSnapshot {
        index: usize,
        name: String,
    },
    Tempo {
        bpm: f64,
    },
    Enabled {
        at: Place,
        on: bool,
    },
    Param {
        at: Place,
        id: String,
        value: f32,
    },
    /// A value typed as text, such as "120 Hz".
    ParamText {
        at: Place,
        id: String,
        text: String,
    },
    Move {
        at: Place,
        row: i64,
        position: i64,
    },
    Add {
        path: usize,
        row: i64,
        position: i64,
        model: String,
        stereo: bool,
    },
    Remove {
        at: Place,
    },
    Model {
        at: Place,
        model: String,
        stereo: bool,
    },
}

impl Change {
    fn label(&self) -> &'static str {
        match self {
            Change::Rename { .. } => "rename preset",
            Change::RenameSnapshot { .. } => "rename snapshot",
            Change::Tempo { .. } => "tempo",
            Change::Enabled { .. } => "bypass",
            Change::Param { .. } | Change::ParamText { .. } => "setting",
            Change::Move { .. } => "move block",
            Change::Add { .. } => "add block",
            Change::Remove { .. } => "remove block",
            Change::Model { .. } => "change model",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum Command {
    State,
    ImportHxEdit {
        path: Option<PathBuf>,
    },
    Open {
        path: PathBuf,
    },
    Browse,
    Preset {
        slot: Slot,
        snapshot: usize,
    },
    Format {
        slot: Slot,
        path: usize,
        node: String,
        id: String,
        value: f32,
    },
    Edit {
        slot: Slot,
        snapshot: usize,
        change: Value,
    },
    Copy {
        slot: Slot,
    },
    Paste {
        slot: Slot,
    },
    Swap {
        slot: Slot,
        with: Slot,
    },
    ImportPreset {
        slot: Slot,
        path: PathBuf,
    },
    ExportPreset {
        slot: Slot,
        path: PathBuf,
    },
    Undo,
    Redo,
    Save {
        path: Option<PathBuf>,
    },
    Devices,
}

impl App {
    /// `data` is the app's own folder.
    pub fn new(data: PathBuf) -> App {
        let catalog = Catalog::load(&data.join(DATA)).ok();
        App {
            data,
            catalog,
            doc: None,
            saved_as: None,
            dirty: false,
            undo: vec![],
            redo: vec![],
            copied: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    fn state(&self) -> Value {
        json!({
            "hasData": self.catalog.is_some(),
            "hxEdit": catalog::installed(),
            "document": self.doc.as_ref().map(view::document),
            "savedAs": self.saved_as.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy()),
            "suggested": self.doc.as_ref().map(suggested_name),
            "dirty": self.dirty,
            "undo": self.undo.last().map(|s| &s.label),
            "redo": self.redo.last().map(|s| &s.label),
            "canPaste": self.copied.is_some(),
        })
    }

    pub fn run(&mut self, command: Command) -> Result<Value> {
        match command {
            Command::State => {}
            Command::ImportHxEdit { path } => {
                let Some(from) = path.or_else(catalog::installed) else {
                    return invalid("HX Edit was not found. Choose where it is.");
                };
                std::fs::create_dir_all(&self.data)
                    .map_err(crate::io("Could not create the app's folder"))?;
                self.catalog = Some(catalog::import(&from, &self.data.join(DATA))?);
            }
            Command::Open { path } => {
                let doc = if path.is_dir() {
                    let Some(catalog) = &self.catalog else {
                        return invalid("Import the HX Edit data first, then open this backup.");
                    };
                    device::open_backup(&path, catalog)?
                } else {
                    Document::open(&path)?
                };
                self.doc = Some(doc);
                self.saved_as = None;
                self.dirty = false;
                self.undo.clear();
                self.redo.clear();
            }
            Command::Browse => return Ok(self.catalog.as_ref().map_or(json!([]), Catalog::browse)),
            Command::Preset { slot, snapshot } => {
                return Ok(view::preset(
                    self.at(slot)?,
                    self.catalog.as_ref(),
                    snapshot,
                ))
            }
            Command::Format {
                slot,
                path,
                node,
                id,
                value,
            } => {
                let model = self
                    .at(slot)?
                    .pointer(&format!("/tone/dsp{path}/{node}/@model"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let text = self
                    .catalog
                    .as_ref()
                    .and_then(|c| Some(c.inner.format(c.param(model, &id)?, value)));
                return Ok(json!(text));
            }
            Command::Edit {
                slot,
                snapshot,
                change,
            } => {
                let change: Change = serde_json::from_value(change)?;
                let before = self.at(slot)?.clone();
                let mut after = before.clone();
                let added = apply(&mut after, self.catalog.as_ref(), snapshot, &change)?;
                self.commit(change.label(), vec![(slot, after)])?;
                let mut state = self.state();
                state["added"] = json!(added);
                return Ok(state);
            }
            Command::Copy { slot } => {
                let preset = self.at(slot)?;
                if document::is_empty(preset) {
                    return invalid("This slot is empty.");
                }
                self.copied = Some(preset.clone());
            }
            Command::Paste { slot } => {
                let Some(preset) = self.copied.clone() else {
                    return invalid("Copy a preset first.");
                };
                self.put(slot, preset, "paste preset")?;
            }
            Command::Swap { slot, with } => {
                let (a, b) = (self.at(slot)?.clone(), self.at(with)?.clone());
                self.commit("move preset", vec![(slot, b), (with, a)])?;
            }
            Command::ImportPreset { slot, path } => {
                let mut doc = Document::open(&path)?;
                if doc.kind != Kind::Preset {
                    return invalid("Choose a single preset (.hlx) file.");
                }
                self.put(slot, doc.setlists[0].presets.remove(0), "import preset")?;
            }
            Command::ExportPreset { slot, path } => {
                let doc = self.doc()?;
                if doc.kind == Kind::DeviceCopy {
                    doc.encode()?;
                }
                if document::same_file(&path, &doc.source) {
                    return invalid(
                        "Choose a different name. Rigkeeper never changes the file you opened.",
                    );
                }
                let preset = self.at(slot)?;
                if document::is_empty(preset) {
                    return invalid("This slot is empty.");
                }
                document::save_preset(&path, preset)?;
            }
            Command::Undo => self.step(true)?,
            Command::Redo => self.step(false)?,
            Command::Save { path } => {
                let Some(path) = path.or_else(|| self.saved_as.clone()) else {
                    return invalid("Choose where to save.");
                };
                self.doc()?.save(&path)?;
                self.saved_as = Some(path);
                self.dirty = false;
            }
            Command::Devices => return Ok(json!(device::list()?)),
        }
        Ok(self.state())
    }

    fn doc(&self) -> Result<&Document> {
        match &self.doc {
            Some(doc) => Ok(doc),
            None => invalid("Open a file first."),
        }
    }

    fn at(&self, slot: Slot) -> Result<&Value> {
        let found = self
            .doc()?
            .setlists
            .get(slot.setlist)
            .and_then(|s| s.presets.get(slot.preset));
        match found {
            Some(preset) => Ok(preset),
            None => invalid("That preset is not in this file."),
        }
    }

    /// Put a preset from elsewhere into a slot, if it is for this device.
    fn put(&mut self, slot: Slot, preset: Value, label: &str) -> Result<()> {
        let id = |p: &Value| p.get("device").and_then(Value::as_u64);
        let here = id(self.at(slot)?).or_else(|| {
            self.doc.as_ref()?.setlists[slot.setlist]
                .presets
                .iter()
                .find_map(id)
        });
        if let (Some(from), Some(here)) = (id(&preset), here) {
            // Helix Floor, Rack and LT share preset files. The others have
            // different inputs, outputs and paths.
            let helix = |id: u64| matches!(id, 0x0021_0001 | 0x0021_0002 | 0x0021_0004);
            if from != here && !(helix(from) && helix(here)) {
                return invalid(format!(
                    "That preset is for {}, so it cannot go in a file for {}.",
                    view::device_name(Some(from)).unwrap_or("another device"),
                    view::device_name(Some(here)).unwrap_or("this device"),
                ));
            }
        }
        self.commit(label, vec![(slot, preset)])
    }

    fn commit(&mut self, label: &str, changes: Vec<(Slot, Value)>) -> Result<()> {
        let Some(doc) = &mut self.doc else {
            return invalid("Open a file first.");
        };
        if doc.kind == Kind::DeviceCopy {
            return invalid(
                "This backup is for viewing only. To edit, open a .hlx, .hls or .hxb file from HX Edit.",
            );
        }
        let mut before = Vec::new();
        for (slot, value) in changes {
            let preset = &mut doc.setlists[slot.setlist].presets[slot.preset];
            if *preset != value {
                let old = std::mem::replace(preset, value);
                before.push((slot.setlist, slot.preset, old));
            }
        }
        if before.is_empty() {
            return Ok(());
        }
        self.undo.push(Step {
            label: label.into(),
            presets: before,
        });
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        Ok(())
    }

    fn step(&mut self, back: bool) -> Result<()> {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let (Some(mut step), Some(doc)) = (from.pop(), &mut self.doc) else {
            return Ok(());
        };
        for (setlist, preset, value) in step.presets.iter_mut().rev() {
            std::mem::swap(&mut doc.setlists[*setlist].presets[*preset], value);
        }
        to.push(step);
        self.dirty = true;
        Ok(())
    }
}

fn suggested_name(doc: &Document) -> String {
    let stem = doc
        .source
        .file_stem()
        .map_or("Untitled".into(), |s| s.to_string_lossy());
    format!("{stem} (edited).{}", doc.kind.extension())
}

fn apply(
    preset: &mut Value,
    catalog: Option<&Catalog>,
    snapshot: usize,
    change: &Change,
) -> Result<Option<String>> {
    let needs_data = || match catalog {
        Some(catalog) => Ok(catalog),
        None => invalid("Import the HX Edit data first to change blocks and settings."),
    };
    macro_rules! at {
        ($place:expr) => {
            At {
                path: $place.path,
                node: &$place.node,
            }
        };
    }
    match change {
        Change::Rename { name } => edit::rename(preset, name)?,
        Change::RenameSnapshot { index, name } => edit::rename_snapshot(preset, *index, name)?,
        Change::Tempo { bpm } => edit::set_tempo(preset, snapshot, *bpm)?,
        Change::Enabled { at, on } => edit::set_enabled(preset, &at!(at), snapshot, *on)?,
        Change::Param { at, id, value } => {
            edit::set_param(preset, needs_data()?, &at!(at), snapshot, id, *value)?
        }
        Change::ParamText { at, id, text } => {
            let catalog = needs_data()?;
            let model = preset
                .pointer(&format!("/tone/dsp{}/{}/@model", at.path, at.node))
                .and_then(Value::as_str)
                .unwrap_or("");
            let Some(value) = catalog
                .param(model, id)
                .and_then(|param| catalog.inner.parse(param, text))
            else {
                return invalid(format!("\"{text}\" is not a value this setting can have."));
            };
            edit::set_param(preset, catalog, &at!(at), snapshot, id, value)?
        }
        Change::Move { at, row, position } => edit::move_block(
            preset,
            &at!(at),
            Cell {
                row: *row,
                position: *position,
            },
        )?,
        Change::Add {
            path,
            row,
            position,
            model,
            stereo,
        } => {
            let cell = Cell {
                row: *row,
                position: *position,
            };
            return edit::add_block(preset, needs_data()?, *path, cell, model, *stereo).map(Some);
        }
        Change::Remove { at } => edit::remove_block(preset, &at!(at))?,
        Change::Model { at, model, stereo } => {
            edit::change_model(preset, needs_data()?, &at!(at), model, *stereo)?
        }
    }
    Ok(None)
}

/// Where the app keeps its own files on this computer, bringing over what it
/// saved when it was called Patchwright.
pub fn data_folder() -> PathBuf {
    let (folder, former) = (folder_named("Rigkeeper"), folder_named("Patchwright"));
    // If this fails, the app asks for the HX Edit data again.
    let _ = catalog::adopt(&former.join(DATA), &folder.join(DATA));
    folder
}

fn folder_named(name: &str) -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support").join(name)
    } else {
        home.join(".local/share").join(name.to_lowercase())
    }
}
