//! What the window needs to draw a preset, worked out from its JSON.

use hx_catalog::Kind;
use hx_proto::rpc::ControlLayout;
use hx_proto::PROFILES;
use serde_json::{json, Map, Value};

use crate::catalog::Catalog;
use crate::document::{is_empty, preset_name, Document, Setlist};
use crate::edit::{self, block_number, value_as_f32};

pub fn device_name(id: Option<u64>) -> Option<&'static str> {
    PROFILES
        .iter()
        .find(|p| id == Some(u64::from(p.device_id)))
        .map(|p| p.name)
}

fn setlist_device(setlist: &Setlist) -> Option<u64> {
    setlist
        .presets
        .iter()
        .find_map(|p| p.get("device")?.as_u64())
}

/// `03B`, using the number of presets per bank of the device it came from.
fn slot_label(setlist: &Setlist, index: usize) -> String {
    let id = setlist_device(setlist);
    let per_bank = PROFILES
        .iter()
        .find(|p| id == Some(u64::from(p.device_id)))
        .map_or(4, |p| p.presets_per_bank);
    hx_proto::rpc::slot_label_for(index as i64, per_bank)
}

pub fn document(doc: &Document) -> Value {
    let setlists: Vec<Value> = doc
        .setlists
        .iter()
        .map(|setlist| {
            let presets: Vec<Value> = setlist
                .presets
                .iter()
                .enumerate()
                .map(|(index, preset)| {
                    json!({
                        "slot": slot_label(setlist, index),
                        "name": preset_name(preset),
                        "empty": is_empty(preset),
                    })
                })
                .collect();
            json!({ "name": setlist.name, "presets": presets })
        })
        .collect();
    json!({
        "kind": format!("{:?}", doc.kind),
        "file": doc.source.file_name().map(|n| n.to_string_lossy()),
        "device": doc.setlists.iter().find_map(setlist_device).and_then(|id| device_name(Some(id))),
        "notes": doc.notes,
        "setlists": setlists,
    })
}

fn snapshot_value<'a>(
    preset: &'a Value,
    snapshot: usize,
    path: usize,
    key: &str,
    param: &str,
) -> Option<&'a Value> {
    preset
        .get("tone")?
        .get(format!("snapshot{snapshot}"))?
        .get("controllers")?
        .get(format!("dsp{path}"))?
        .get(key)?
        .get(param)?
        .get("@value")
}

fn params(
    preset: &Value,
    catalog: Option<&Catalog>,
    snapshot: usize,
    path: usize,
    key: &str,
    node: &Map<String, Value>,
) -> Vec<Value> {
    let model = node.get("@model").and_then(Value::as_str).unwrap_or("");
    let floor = preset.get("device").and_then(Value::as_u64) != Some(0x0021_0006)
        && preset.get("device").and_then(Value::as_u64) != Some(0x0021_000B);
    let layout = if floor {
        ControlLayout::Helix
    } else {
        ControlLayout::Stomp
    };
    let known = catalog.and_then(|c| c.model(model));
    let order = |id: &str| {
        known
            .and_then(|m| m.params.iter().position(|p| p.id == id))
            .unwrap_or(usize::MAX)
    };
    let mut ids: Vec<&String> = node
        .iter()
        .filter(|(id, value)| {
            matches!(id.as_str(), "@mic" | "@trails" | "@input" | "@output")
                || (!id.starts_with('@') && !value.is_object() && !value.is_array())
        })
        .map(|(id, _)| id)
        .collect();
    ids.sort_by_key(|id| order(id));

    ids.into_iter()
        .map(|id| {
            let held = snapshot_value(preset, snapshot, path, key, id);
            let value = held.unwrap_or(&node[id]);
            let number = value_as_f32(value);
            let assigned = preset
                .pointer(&format!("/tone/controller/dsp{path}/{key}"))
                .and_then(|c| c.get(id)?.get("@controller")?.as_i64())
                .and_then(|n| layout.source(n))
                .map(|s| s.label());
            let mut out = json!({
                "id": id,
                "name": id.trim_start_matches('@'),
                "value": value,
                "text": value.to_string(),
                "perSnapshot": held.is_some(),
                "assigned": assigned,
                "editable": false,
            });
            let param = known.and_then(|m| m.params.iter().find(|p| &p.id == id));
            if let (Some(catalog), Some(param), Some(number)) = (catalog, param, number) {
                out["name"] = json!(param.name);
                out["text"] = json!(catalog.inner.format(param, number));
                out["min"] = json!(param.min);
                out["max"] = json!(param.max);
                out["default"] = json!(param.default);
                out["editable"] = json!(param.kind != Kind::Text);
                out["kind"] = json!(match param.kind {
                    Kind::Switch => "switch",
                    Kind::Enum => "menu",
                    _ => "knob",
                });
                if param.kind == Kind::Enum && param.max - param.min <= 200.0 {
                    let choices: Vec<Value> = (param.min as i64..=param.max as i64)
                        .map(|n| json!([n, catalog.inner.format(param, n as f32)]))
                        .collect();
                    out["choices"] = json!(choices);
                }
            }
            out
        })
        .collect()
}

fn node_view(
    preset: &Value,
    catalog: Option<&Catalog>,
    snapshot: usize,
    path: usize,
    key: &str,
) -> Option<Value> {
    let node = preset
        .pointer(&format!("/tone/dsp{path}/{key}"))?
        .as_object()?;
    let model = node.get("@model").and_then(Value::as_str).unwrap_or("");
    let known = catalog.and_then(|c| c.model(model));
    Some(json!({
        "key": key,
        "model": model,
        "name": known.map_or(model, |m| m.name.as_str()),
        "known": known.is_some(),
        "params": params(preset, catalog, snapshot, path, key, node),
    }))
}

fn block_view(
    preset: &Value,
    catalog: Option<&Catalog>,
    snapshot: usize,
    path: usize,
    key: &str,
) -> Option<Value> {
    let mut out = node_view(preset, catalog, snapshot, path, key)?;
    let node = preset.pointer(&format!("/tone/dsp{path}/{key}"))?;
    let model = node["@model"].as_str().unwrap_or("");
    let own = node["@enabled"].as_bool().unwrap_or(true);
    let states: Vec<bool> = (0..8)
        .map_while(|n| preset.pointer(&format!("/tone/snapshot{n}")))
        .map(|s| {
            s.pointer(&format!("/blocks/dsp{path}/{key}"))
                .and_then(Value::as_bool)
                .unwrap_or(own)
        })
        .collect();
    let cab = node["@cab"].as_str();
    out["row"] = json!(node["@path"].as_i64().unwrap_or(0));
    out["position"] = json!(node["@position"].as_i64().unwrap_or(0));
    out["category"] = json!(catalog.and_then(|c| c.inner.category_of(model)));
    out["categoryName"] = json!(catalog
        .and_then(|c| c.inner.category(c.inner.category_of(model)?))
        .map(|c| c.name.clone()));
    out["stereo"] = json!(crate::catalog::is_stereo(node));
    out["enabled"] = json!(states.get(snapshot).copied().unwrap_or(own));
    out["states"] = json!(states);
    out["load"] = json!(catalog.and_then(|c| c.load_of(node)));
    out["cab"] = json!(cab.and_then(|cab| node_view(preset, catalog, snapshot, path, cab)));
    out["footswitch"] = json!(preset
        .pointer(&format!("/tone/footswitch/dsp{path}/{key}/@fs_index"))
        .and_then(Value::as_i64));
    Some(out)
}

pub fn preset(preset: &Value, catalog: Option<&Catalog>, snapshot: usize) -> Value {
    let Some(tone) = preset
        .get("tone")
        .and_then(Value::as_object)
        .filter(|t| !t.is_empty())
    else {
        return json!({ "empty": true, "name": preset_name(preset) });
    };
    let snapshots: Vec<Value> = (0..8)
        .map_while(|n| tone.get(&format!("snapshot{n}")))
        .map(|s| json!({ "name": s["@name"], "tempo": s["@tempo"] }))
        .collect();
    let snapshot = snapshot.min(snapshots.len().saturating_sub(1));
    let mut paths = Vec::new();
    for path in 0..2 {
        let Some(nodes) = tone
            .get(&format!("dsp{path}"))
            .and_then(Value::as_object)
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let mut keys: Vec<(usize, &String)> = nodes
            .keys()
            .filter_map(|k| Some((block_number(k)?, k)))
            .collect();
        keys.sort();
        let blocks: Vec<Value> = keys
            .into_iter()
            .filter_map(|(_, key)| block_view(preset, catalog, snapshot, path, key))
            .collect();
        let cells: Vec<Value> = (0..2)
            .flat_map(|row| (0..edit::ROW).map(move |position| edit::Cell { row, position }))
            .filter(|cell| edit::cell_exists(preset, path, *cell))
            .map(|cell| json!([cell.row, cell.position]))
            .collect();
        let topology = preset
            .pointer(&format!("/tone/global/@topology{path}"))
            .and_then(Value::as_str)
            .unwrap_or("A");
        let ends: Map<String, Value> = ["inputA", "inputB", "split", "join", "outputA", "outputB"]
            .into_iter()
            .filter_map(|key| {
                let mut view = node_view(preset, catalog, snapshot, path, key)?;
                view["position"] = nodes[key].get("@position").cloned().unwrap_or(Value::Null);
                Some((key.to_owned(), view))
            })
            .collect();
        paths.push(json!({
            "path": path,
            "topology": topology,
            "blocks": blocks,
            "cells": cells,
            "ends": ends,
            "load": catalog.map(|c| edit::path_load(preset, c, path) / edit::PATH_BUDGET),
        }));
    }
    json!({
        "empty": false,
        "name": preset_name(preset),
        "device": device_name(preset.get("device").and_then(Value::as_u64)),
        "tempo": tone.get(&format!("snapshot{snapshot}")).and_then(|s| s.get("@tempo"))
            .or_else(|| preset.pointer("/tone/global/@tempo")),
        "snapshot": snapshot,
        "loadsWith": edit::current_snapshot(preset),
        "snapshots": snapshots,
        "paths": paths,
    })
}
