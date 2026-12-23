//! What each model is called and what its knobs do.
//!
//! These facts come from the data files inside the person's own copy of
//! HX Edit. They belong to Line 6, so none are shipped with this app. The
//! files are copied once into the app's own folder, so the app keeps working
//! after HX Edit is gone.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use hx_catalog::{Category, Kind, Model, Param};
use serde_json::{json, Map, Value};

use crate::{invalid, io, Error, Result};

const NEEDED: &[&str] = &["HX_ModelCatalog.json", "HelixControls.json", "Helix.sym"];
const HELIX_FLOOR: u64 = 0x0021_0001;

/// Details the model files hold that `hx_catalog` does not carry.
#[derive(Default)]
struct Extra {
    has_mono: bool,
    has_stereo: bool,
    on_floor: bool,
    default_stereo: HashMap<String, Value>,
}

pub struct Catalog {
    pub inner: hx_catalog::Catalog,
    extra: HashMap<String, Extra>,
}

/// The value of `@type` a new block of this category gets. Only values seen
/// in presets HX Edit exported are here; anything else is not offered.
fn block_type(category: u32, model: &Model) -> Option<i64> {
    let has = |id: &str| model.params.iter().any(|p| p.id == id);
    match category {
        // Polyphonic pitch models, tone generators and the newer cabs use
        // other values.
        _ if ["Poly", "Generator", "Subtractive", "CabMicIr"]
            .iter()
            .any(|part| model.id.contains(part)) =>
        {
            None
        }
        Category::AMP | Category::PREAMP => Some(1),
        Category::CAB => Some(2),
        1..=9 | 15 | 16 => Some(if has("@trails") { 7 } else { 0 }),
        _ => None,
    }
}

impl Catalog {
    pub fn load(dir: &Path) -> Result<Catalog> {
        let inner = hx_catalog::Catalog::load_from(dir)?;
        let mut extra = HashMap::new();
        for path in model_files(dir)? {
            let bytes =
                std::fs::read(&path).map_err(io(format!("Could not read {}", path.display())))?;
            let Ok(Value::Array(models)) = serde_json::from_slice(&bytes) else {
                continue;
            };
            for model in models {
                let Some(id) = model["symbolicID"].as_str() else {
                    continue;
                };
                let mut e = Extra {
                    has_mono: model["mono"] == true,
                    has_stereo: model["stereo"] == true,
                    on_floor: model["devices"].as_array().is_none_or(|devices| {
                        devices
                            .iter()
                            .any(|d| d["id"].as_u64() == Some(HELIX_FLOOR))
                    }),
                    ..Extra::default()
                };
                for param in model["params"].as_array().into_iter().flatten() {
                    let Some(pid) = param["symbolicID"].as_str() else {
                        continue;
                    };
                    if let Some(value) = param.get("default_stereo") {
                        e.default_stereo.insert(pid.into(), value.clone());
                    }
                }
                extra.insert(id.to_owned(), e);
            }
        }
        Ok(Catalog { inner, extra })
    }

    pub fn model(&self, id: &str) -> Option<&Model> {
        self.inner.model(id)
    }

    pub fn param<'a>(&'a self, model: &str, id: &str) -> Option<&'a Param> {
        self.model(model)?.params.iter().find(|p| p.id == id)
    }

    /// What a block costs its path, out of 75 on a Helix Floor.
    pub fn load_of(&self, node: &Value) -> Option<f32> {
        let model = self.model(node.get("@model")?.as_str()?)?;
        let extra = self.extra.get(&model.id)?;
        let stereo = is_stereo(node) || (extra.has_stereo && !extra.has_mono);
        let loads = model.loads;
        loads
            .helix
            .or(if stereo { loads.stereo } else { None })
            .or(loads.mono)
            .or(loads.stereo)
    }

    fn addable(&self, category: u32, model: &Model) -> bool {
        block_type(category, model).is_some()
            && self.extra.get(&model.id).is_some_and(|e| e.on_floor)
            && !(category == Category::CAB && self.is_dual_cab(&model.id))
    }

    /// Dual cabs are two linked nodes. They reuse the single cabs' ids, so
    /// only an id that appears on no single shelf is a dual one.
    fn is_dual_cab(&self, id: &str) -> bool {
        self.inner.category(Category::CAB).is_some_and(|c| {
            !c.subcategories
                .iter()
                .any(|s| s.name.starts_with("Single") && s.models.iter().any(|m| m == id))
        })
    }

    /// A new block node with every setting at its default.
    pub fn new_block(&self, id: &str, stereo: bool) -> Result<Map<String, Value>> {
        let (Some(model), Some(category)) = (self.model(id), self.inner.category_of(id)) else {
            return invalid("That model is not in the HX Edit data.");
        };
        if !self.addable(category, model) {
            return invalid(format!("{} cannot be added yet.", model.name));
        }
        let extra = &self.extra[id];
        let both = extra.has_mono && extra.has_stereo;
        let stereo = if both { stereo } else { extra.has_stereo };
        let mut node = Map::new();
        node.insert("@model".into(), json!(id));
        node.insert("@type".into(), json!(block_type(category, model)));
        node.insert("@enabled".into(), json!(true));
        node.insert("@no_snapshot_bypass".into(), json!(false));
        if both {
            node.insert("@stereo".into(), json!(stereo));
        }
        for param in &model.params {
            if matches!(param.id.as_str(), "@enabled" | "@stereo") {
                continue;
            }
            let special = extra
                .default_stereo
                .get(&param.id)
                .filter(|_| stereo)
                .and_then(Value::as_f64);
            let value = special.map_or(param.default, |v| v as f32);
            node.insert(param.id.clone(), file_value(param.kind, value));
        }
        Ok(node)
    }

    /// The model picker's contents.
    pub fn browse(&self) -> Value {
        let mut categories = Vec::new();
        for category in self.inner.categories() {
            if category.paired || !category.is_effect() {
                continue;
            }
            let mut seen = HashSet::new();
            let models: Vec<Value> = category
                .models
                .iter()
                .filter(|id| seen.insert(id.as_str()))
                .filter_map(|id| self.model(id))
                .filter(|m| self.addable(category.id, m))
                .map(|m| {
                    let e = &self.extra[&m.id];
                    let legacy = category
                        .subcategories
                        .iter()
                        .any(|s| s.name.contains("Legacy") && s.models.contains(&m.id));
                    json!({
                        "id": m.id, "name": m.name, "legacy": legacy,
                        "mono": e.has_mono, "stereo": e.has_stereo,
                        "load": m.loads.mono.or(m.loads.stereo),
                        "loadStereo": m.loads.stereo.or(m.loads.mono),
                    })
                })
                .collect();
            if !models.is_empty() {
                categories.push(json!({
                    "id": category.id, "name": category.name, "models": models,
                }));
            }
        }
        json!(categories)
    }
}

pub fn is_stereo(node: &Value) -> bool {
    node.get("@stereo") == Some(&Value::Bool(true))
}

/// A setting's value as HX Edit writes it: switches as booleans, menus as
/// whole numbers, and knobs as numbers with no fraction when they are whole.
pub fn file_value(kind: Kind, value: f32) -> Value {
    match kind {
        Kind::Switch => json!(value >= 0.5),
        Kind::Enum => json!(value.round() as i64),
        _ if value.fract() == 0.0 && value.abs() < 1e9 => json!(value as i64),
        _ => json!(f64::from(value)),
    }
}

fn model_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(io(format!("Could not read {}", dir.display())))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "models") && path.is_file())
        .collect();
    files.sort();
    Ok(files)
}

/// Where HX Edit's data files are under a folder the person chose: the app
/// itself, its `Contents` folder, or the `Resources` folder.
fn resources_in(chosen: &Path) -> Option<PathBuf> {
    [
        "",
        "Resources",
        "Contents/Resources",
        "HX Edit.app/Contents/Resources",
    ]
    .iter()
    .map(|sub| chosen.join(sub))
    .find(|dir| NEEDED.iter().all(|file| dir.join(file).is_file()))
}

/// Usual places HX Edit is installed on a Mac.
pub fn installed() -> Option<PathBuf> {
    let mut places = vec![
        PathBuf::from("/Applications/Line 6/HX Edit.app"),
        PathBuf::from("/Applications/HX Edit.app"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        places.push(Path::new(&home).join("Applications/HX Edit.app"));
    }
    places.into_iter().find(|p| resources_in(p).is_some())
}

/// Copy the data files from the person's HX Edit into `store`, after checking
/// they load. A copy already there is replaced only once the new one works.
pub fn import(chosen: &Path, store: &Path) -> Result<Catalog> {
    let Some(from) = resources_in(chosen) else {
        return invalid(
            "No HX Edit data was found there. Choose the HX Edit app, or the Contents folder from inside it.",
        );
    };
    Catalog::load(&from)?;
    let fresh = store.with_extension("new");
    let copy = || -> std::io::Result<()> {
        if fresh.exists() {
            std::fs::remove_dir_all(&fresh)?;
        }
        std::fs::create_dir_all(&fresh)?;
        for name in NEEDED {
            std::fs::copy(from.join(name), fresh.join(name))?;
        }
        for path in model_files(&from).map_err(std::io::Error::other)? {
            std::fs::copy(&path, fresh.join(path.file_name().expect("a listed file")))?;
        }
        if store.exists() {
            std::fs::remove_dir_all(store)?;
        }
        std::fs::rename(&fresh, store)
    };
    copy().map_err(io("Could not copy the HX Edit data"))?;
    Catalog::load(store)
}

/// Copy data that an earlier version imported, unless there is some already.
/// The old copy is left alone, so the old version still works.
pub fn adopt(former: &Path, store: &Path) -> Result<()> {
    if store.exists() || !former.is_dir() {
        return Ok(());
    }
    if let Some(folder) = store.parent() {
        std::fs::create_dir_all(folder).map_err(io("Could not create the app's folder"))?;
    }
    import(former, store).map(drop)
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Invalid(e.to_string())
    }
}
