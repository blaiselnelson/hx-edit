//! Changes to one preset.
//!
//! A preset names its blocks `block0`, `block1` and so on, and snapshots,
//! controllers and footswitches refer to blocks by those names. Every change
//! here keeps the references right.

use hx_catalog::{Kind, Param};
use serde_json::{json, Map, Value};

use crate::catalog::{file_value, Catalog};
use crate::{invalid, Result};

/// Blocks along one row of a Helix Floor path.
pub const ROW: i64 = 8;
/// What one path's processor holds, in HX Edit's units. TonePush measured
/// this on a Helix Floor with firmware 3.80.
pub const PATH_BUDGET: f32 = 75.0;
pub const NAME_LENGTH: usize = 16;
pub const SNAPSHOT_NAME_LENGTH: usize = 10;
const SNAPSHOTS: usize = 8;

type Node = Map<String, Value>;

pub struct At<'a> {
    pub path: usize,
    pub node: &'a str,
}

fn dsp(path: usize) -> String {
    format!("dsp{path}")
}

pub fn tone(preset: &mut Value) -> Result<&mut Node> {
    match preset.get_mut("tone").and_then(Value::as_object_mut) {
        Some(tone) => Ok(tone),
        None => invalid("This slot is empty."),
    }
}

fn path_mut(preset: &mut Value, path: usize) -> Result<&mut Node> {
    match tone(preset)?
        .get_mut(&dsp(path))
        .and_then(Value::as_object_mut)
    {
        Some(nodes) => Ok(nodes),
        None => invalid("This preset does not have that path."),
    }
}

fn node_mut<'a>(preset: &'a mut Value, at: &At) -> Result<&'a mut Node> {
    match path_mut(preset, at.path)?
        .get_mut(at.node)
        .and_then(Value::as_object_mut)
    {
        Some(node) => Ok(node),
        None => invalid("That block is no longer there."),
    }
}

/// The number in `block3`, for blocks only.
pub fn block_number(key: &str) -> Option<usize> {
    key.strip_prefix("block")?.parse().ok()
}

pub fn current_snapshot(preset: &Value) -> usize {
    preset
        .pointer("/tone/global/@current_snapshot")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize
}

fn check_name(name: &str, longest: usize) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return invalid("Enter a name.");
    }
    if name.chars().count() > longest {
        return invalid(format!("Names can be up to {longest} characters."));
    }
    if !name.chars().all(|c| c == ' ' || c.is_ascii_graphic()) {
        return invalid(
            "Use only plain letters, numbers and symbols. The Helix cannot show others.",
        );
    }
    Ok(name)
}

pub fn rename(preset: &mut Value, name: &str) -> Result<()> {
    let name = check_name(name, NAME_LENGTH)?;
    tone(preset)?;
    match preset.get_mut("meta").and_then(Value::as_object_mut) {
        Some(meta) => meta.insert("name".into(), json!(name)),
        None => return invalid("This slot is empty."),
    };
    Ok(())
}

pub fn rename_snapshot(preset: &mut Value, index: usize, name: &str) -> Result<()> {
    let name = check_name(name, SNAPSHOT_NAME_LENGTH)?;
    let snapshot = snapshot_mut(preset, index)?;
    snapshot.insert("@name".into(), json!(name));
    snapshot.insert("@custom_name".into(), json!(true));
    Ok(())
}

fn snapshot_mut(preset: &mut Value, index: usize) -> Result<&mut Node> {
    match tone(preset)?
        .get_mut(&format!("snapshot{index}"))
        .and_then(Value::as_object_mut)
    {
        Some(snapshot) => Ok(snapshot),
        None => invalid("This preset does not have that snapshot."),
    }
}

/// Set the tempo. Snapshots each store one too, so the one being edited is
/// set as well, and the preset's own when that snapshot is the one it loads.
pub fn set_tempo(preset: &mut Value, snapshot: usize, bpm: f64) -> Result<()> {
    if !(20.0..=240.0).contains(&bpm) {
        return invalid("Tempo must be from 20 to 240 BPM.");
    }
    let value = file_value(Kind::Continuous, ((bpm * 10.0).round() / 10.0) as f32);
    let current = current_snapshot(preset);
    if let Ok(s) = snapshot_mut(preset, snapshot) {
        s.insert("@tempo".into(), value.clone());
    }
    if snapshot == current {
        if let Some(global) = tone(preset)?
            .get_mut("global")
            .and_then(Value::as_object_mut)
        {
            global.insert("@tempo".into(), value);
        }
    }
    Ok(())
}

/// Switch a block on or off in one snapshot.
///
/// HX Edit keeps the block's own `@enabled` equal to its state in the
/// snapshot the preset loads with, so both are kept in step.
pub fn set_enabled(preset: &mut Value, at: &At, snapshot: usize, on: bool) -> Result<()> {
    let current = current_snapshot(preset);
    let node = node_mut(preset, at)?;
    if !node.contains_key("@enabled") {
        return invalid("This block cannot be switched off.");
    }
    let every_snapshot = node.get("@no_snapshot_bypass") == Some(&Value::Bool(true));
    let mut own = every_snapshot || snapshot == current;
    for index in 0..SNAPSHOTS {
        if !every_snapshot && index != snapshot {
            continue;
        }
        let state = tone(preset)?
            .get_mut(&format!("snapshot{index}"))
            .and_then(|s| s.pointer_mut(&format!("/blocks/{}/{}", dsp(at.path), at.node)));
        match state {
            Some(state) => *state = json!(on),
            // No snapshot state is stored, so the block's own is all there is.
            None => own |= index == snapshot,
        }
    }
    if own {
        node_mut(preset, at)?.insert("@enabled".into(), json!(on));
    }
    Ok(())
}

pub fn value_as_f32(value: &Value) -> Option<f32> {
    match value {
        Value::Bool(b) => Some(f32::from(u8::from(*b))),
        other => other.as_f64().map(|v| v as f32),
    }
}

pub fn accepts(param: &Param, value: f32) -> bool {
    // Limits are stored as f32 and files as f64, so allow for rounding.
    let slack = (param.max - param.min).abs() * 1e-5;
    value.is_finite() && value >= param.min - slack && value <= param.max + slack
}

/// Turn a knob. If snapshots control this setting, only the snapshot being
/// edited changes, and the block's own value follows when that snapshot is
/// the one the preset loads with.
pub fn set_param(
    preset: &mut Value,
    catalog: &Catalog,
    at: &At,
    snapshot: usize,
    id: &str,
    value: f32,
) -> Result<()> {
    let current = current_snapshot(preset);
    let node = node_mut(preset, at)?;
    let model = node.get("@model").and_then(Value::as_str).unwrap_or("");
    let Some(param) = catalog.param(model, id) else {
        return invalid("This setting is not in the HX Edit data, so it cannot be changed safely.");
    };
    if matches!(id, "@enabled" | "@stereo") || !node.contains_key(id) {
        return invalid("That setting cannot be changed here.");
    }
    if param.kind == Kind::Text || !accepts(param, value) {
        return invalid(format!("{} is outside its allowed range.", param.name));
    }
    let value = file_value(param.kind, value.clamp(param.min, param.max));
    let held = tone(preset)?
        .get_mut(&format!("snapshot{snapshot}"))
        .and_then(|s| {
            s.get_mut("controllers")?
                .get_mut(dsp(at.path))?
                .get_mut(at.node)?
                .get_mut(id)
        })
        .and_then(Value::as_object_mut)
        .map(|c| c.insert("@value".into(), value.clone()))
        .is_some();
    if !held || snapshot == current {
        node_mut(preset, at)?.insert(id.into(), value);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// 0 is the main row, 1 is the lower row of a split path.
    pub row: i64,
    pub position: i64,
}

fn cell_of(node: &Value) -> Option<Cell> {
    Some(Cell {
        row: node.get("@path").and_then(Value::as_i64).unwrap_or(0),
        position: node.get("@position")?.as_i64()?,
    })
}

/// Which cells of a path can hold a block, given how the path is split.
pub fn cell_exists(preset: &Value, path: usize, cell: Cell) -> bool {
    if !(0..ROW).contains(&cell.position) {
        return false;
    }
    if cell.row == 0 {
        return true;
    }
    let topology = preset
        .pointer(&format!("/tone/global/@topology{path}"))
        .and_then(Value::as_str)
        .unwrap_or("A");
    let position = |node: &str| {
        preset
            .pointer(&format!("/tone/{}/{node}/@position", dsp(path)))
            .and_then(Value::as_i64)
    };
    let starts = if topology.starts_with('S') {
        position("split")
    } else {
        Some(0)
    };
    let ends = if topology.ends_with('J') {
        position("join")
    } else {
        Some(ROW)
    };
    cell.row == 1
        && topology.contains('B')
        && matches!((starts, ends), (Some(s), Some(e)) if (s..e).contains(&cell.position))
}

fn occupant(preset: &Value, path: usize, cell: Cell) -> Option<String> {
    preset
        .pointer(&format!("/tone/{}", dsp(path)))?
        .as_object()?
        .iter()
        .find(|(key, node)| block_number(key).is_some() && cell_of(node) == Some(cell))
        .map(|(key, _)| key.clone())
}

pub fn path_load(preset: &Value, catalog: &Catalog, path: usize) -> f32 {
    preset
        .pointer(&format!("/tone/{}", dsp(path)))
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, _)| block_number(key).is_some() || key.starts_with("cab"))
        .filter_map(|(_, node)| catalog.load_of(node))
        .sum()
}

/// Refuse a change that makes a path need more than the Helix has. A path
/// that was already over is left editable, as long as it gets no worse.
fn check_budget(before: &Value, after: &Value, catalog: &Catalog, path: usize) -> Result<()> {
    let load = path_load(after, catalog, path);
    if load > PATH_BUDGET + 0.005 && load > path_load(before, catalog, path) {
        return invalid(format!(
            "Path {} does not have enough processing power left for that ({:.0}% needed).",
            path + 1,
            load / PATH_BUDGET * 100.0
        ));
    }
    Ok(())
}

/// Move a block along its path. If another block is there, they swap.
pub fn move_block(preset: &mut Value, at: &At, to: Cell) -> Result<()> {
    if block_number(at.node).is_none() {
        return invalid("Only blocks can be moved.");
    }
    if !cell_exists(preset, at.path, to) {
        return invalid("There is no space for a block there.");
    }
    let node = node_mut(preset, at)?;
    let Some(from) = cell_of(&Value::Object(node.clone())) else {
        return invalid("This block has no position in the file.");
    };
    let other = occupant(preset, at.path, to);
    let mut place = |key: &str, cell: Cell| -> Result<()> {
        let node = node_mut(
            preset,
            &At {
                path: at.path,
                node: key,
            },
        )?;
        node.insert("@position".into(), json!(cell.position));
        if cell.row != 0 || node.contains_key("@path") {
            node.insert("@path".into(), json!(cell.row));
        }
        Ok(())
    };
    if let Some(other) = other.filter(|key| key != at.node) {
        place(&other, from)?;
    }
    place(at.node, to)
}

pub fn add_block(
    preset: &mut Value,
    catalog: &Catalog,
    path: usize,
    cell: Cell,
    model: &str,
    stereo: bool,
) -> Result<String> {
    if !cell_exists(preset, path, cell) || occupant(preset, path, cell).is_some() {
        return invalid("There is no space for a block there.");
    }
    let mut node = catalog.new_block(model, stereo)?;
    node.insert("@path".into(), json!(cell.row));
    node.insert("@position".into(), json!(cell.position));

    let mut changed = preset.clone();
    let nodes = path_mut(&mut changed, path)?;
    let next = nodes
        .keys()
        .filter_map(|k| block_number(k))
        .max()
        .map_or(0, |n| n + 1);
    let key = format!("block{next}");
    nodes.insert(key.clone(), Value::Object(node));
    for index in 0..SNAPSHOTS {
        let states = tone(&mut changed)?
            .get_mut(&format!("snapshot{index}"))
            .and_then(|s| s.get_mut("blocks"))
            .and_then(Value::as_object_mut);
        if let Some(states) = states {
            let states = states.entry(dsp(path)).or_insert_with(|| json!({}));
            if let Some(states) = states.as_object_mut() {
                states.insert(key.clone(), json!(true));
            }
        }
    }
    check_budget(preset, &changed, catalog, path)?;
    *preset = changed;
    Ok(key)
}

/// Every place outside the path itself that names blocks: a map from
/// `dspN` to a map from block name to something.
fn each_reference(
    preset: &mut Value,
    path: usize,
    mut change: impl FnMut(&mut Node),
) -> Result<()> {
    let path = dsp(path);
    let tone = tone(preset)?;
    let mut visit = |holder: Option<&mut Value>| {
        if let Some(map) = holder
            .and_then(|h| h.get_mut(&path))
            .and_then(Value::as_object_mut)
        {
            change(map);
        }
    };
    visit(tone.get_mut("controller"));
    visit(tone.get_mut("footswitch"));
    for index in 0..SNAPSHOTS {
        if let Some(snapshot) = tone.get_mut(&format!("snapshot{index}")) {
            visit(snapshot.get_mut("blocks"));
            visit(snapshot.get_mut("controllers"));
        }
    }
    Ok(())
}

/// Take a block out, with its cabs and everything assigned to it. Later
/// blocks are renumbered so there is no gap, as HX Edit writes them.
pub fn remove_block(preset: &mut Value, at: &At) -> Result<()> {
    if block_number(at.node).is_none() {
        return invalid("Only blocks can be removed.");
    }
    let mut changed = preset.clone();
    let node = node_mut(&mut changed, at)?;
    let cab = node.get("@cab").and_then(Value::as_str).map(str::to_owned);
    let mut gone = vec![at.node.to_owned()];
    gone.extend(cab);
    for key in &gone {
        path_mut(&mut changed, at.path)?.shift_remove(key);
        each_reference(&mut changed, at.path, |map| {
            map.shift_remove(key);
        })?;
        close_gap(&mut changed, at.path, key)?;
    }
    // The cursor only says what is highlighted on screen. Point it at
    // something that is sure to exist.
    if let Some(global) = tone(&mut changed)?
        .get_mut("global")
        .and_then(Value::as_object_mut)
    {
        if global.contains_key("@cursor_group") {
            global.insert("@cursor_group".into(), json!("inputA"));
        }
    }
    *preset = changed;
    Ok(())
}

fn split_key(key: &str) -> Option<(&str, usize)> {
    let digits = key.find(|c: char| c.is_ascii_digit())?;
    Some((&key[..digits], key[digits..].parse().ok()?))
}

/// After `block2` goes, `block3` becomes `block2` and so on.
fn close_gap(preset: &mut Value, path: usize, removed: &str) -> Result<()> {
    let Some((family, number)) = split_key(removed) else {
        return Ok(());
    };
    let renamed = |key: &str| match split_key(key) {
        Some((f, n)) if f == family && n > number => format!("{f}{}", n - 1),
        _ => key.to_owned(),
    };
    let rename_keys = |map: &mut Node| {
        *map = std::mem::take(map)
            .into_iter()
            .map(|(key, value)| (renamed(&key), value))
            .collect();
    };
    let nodes = path_mut(preset, path)?;
    rename_keys(nodes);
    for node in nodes.values_mut() {
        if let Some(cab) = node.get("@cab").and_then(Value::as_str).map(&renamed) {
            node["@cab"] = json!(cab);
        }
    }
    each_reference(preset, path, rename_keys)
}

/// Put a different model in a block. Its place, on/off states and footswitch
/// stay. Settings the new model also has keep their values, and knob
/// assignments to settings it lacks are removed.
pub fn change_model(
    preset: &mut Value,
    catalog: &Catalog,
    at: &At,
    model: &str,
    stereo: bool,
) -> Result<()> {
    let mut changed = preset.clone();
    let old = node_mut(&mut changed, at)?.clone();
    if old.contains_key("@cab") {
        return invalid(
            "This block has a cab built in. Changing its model is not supported yet: \
             remove it and add a new amp and cab instead.",
        );
    }
    let mut new = catalog.new_block(model, stereo)?;
    let old_model = old.get("@model").and_then(Value::as_str).unwrap_or("");
    let category = catalog.inner.category_of(old_model);
    let same_category = category.is_some() && category == catalog.inner.category_of(model);
    for (key, value) in &old {
        let place = matches!(
            key.as_str(),
            "@path" | "@position" | "@enabled" | "@no_snapshot_bypass"
        );
        // "Mix" means the same on two delays, but not on a delay and an amp.
        let fits = same_category
            && !key.starts_with('@')
            && new.contains_key(key)
            && match (catalog.param(old_model, key), catalog.param(model, key)) {
                (Some(a), Some(b)) => {
                    a.kind == b.kind
                        && a.display == b.display
                        && value_as_f32(value).is_some_and(|v| accepts(b, v))
                }
                _ => false,
            };
        if place || fits {
            new.insert(key.clone(), value.clone());
        }
    }
    let kept: Vec<String> = new
        .keys()
        .filter(|k| old.get(*k) == new.get(*k))
        .cloned()
        .collect();
    *node_mut(&mut changed, at)? = new;

    let path = dsp(at.path);
    let tone = tone(&mut changed)?;
    let prune = |holder: Option<&mut Value>| {
        if let Some(map) = holder
            .and_then(|h| h.get_mut(&path))
            .and_then(Value::as_object_mut)
        {
            if let Some(Value::Object(settings)) = map.get_mut(at.node) {
                settings.retain(|id, _| kept.contains(id));
                if settings.is_empty() {
                    map.shift_remove(at.node);
                }
            }
        }
    };
    prune(tone.get_mut("controller"));
    // A footswitch shows the model's name unless the person typed a label.
    let label = tone
        .get_mut("footswitch")
        .and_then(|f| f.get_mut(&path)?.get_mut(at.node)?.get_mut("@fs_label"));
    if let (Some(label), Some(was), Some(now)) =
        (label, catalog.model(old_model), catalog.model(model))
    {
        if label.as_str() == Some(&was.name) {
            *label = json!(now.name);
        }
    }
    for index in 0..SNAPSHOTS {
        if let Some(snapshot) = tone.get_mut(&format!("snapshot{index}")) {
            prune(snapshot.get_mut("controllers"));
        }
    }
    check_budget(preset, &changed, catalog, at.path)?;
    *preset = changed;
    Ok(())
}
