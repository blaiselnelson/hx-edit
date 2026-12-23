"use strict";

// The window. Every change goes to the Rust side, which owns the document
// and decides what is allowed; this file only draws what comes back.

const tauri = window.__TAURI__;
const $ = (id) => document.getElementById(id);

let state = { document: null };
let models = null;
let slot = { setlist: 0, preset: 0 };
let snapshot = 0;
let chosen = null; // { path, node }
let shown = null;
let filter = "";
let copiedName = "";

// ---------------------------------------------------------------- plumbing

async function run(cmd, args = {}) {
  const command = { cmd, ...args };
  if (tauri) return tauri.core.invoke("run", { command });
  const reply = await fetch("/run", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(command),
  });
  const answer = await reply.json();
  if ("error" in answer) throw answer.error;
  return answer.ok;
}

let toastTimer;
function toast(message) {
  const box = $("toast");
  box.textContent = String(message);
  box.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (box.hidden = true), 7000);
}

/** Run something the person asked for, and say so if it fails. */
async function attempt(work) {
  try {
    $("toast").hidden = true;
    return await work();
  } catch (error) {
    toast(error);
    await redraw();
  }
}

/** el("button", { class: "main", onclick }, "Text", child) */
function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value === true ? "" : value);
  }
  node.append(...children.filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

function ask(title, message, yes, no = "Cancel") {
  return new Promise((done) => {
    const box = $("dialog");
    const finish = (answer) => {
      box.oncancel = null;
      box.close();
      done(answer);
    };
    box.oncancel = () => finish(false);
    box.replaceChildren(
      el("h2", {}, title),
      el("p", {}, message),
      el("div", { class: "row" },
        el("button", { onclick: () => finish(false) }, no),
        el("button", { class: "main", onclick: () => finish(true) }, yes)),
    );
    if (!box.open) box.showModal();
  });
}

// ----------------------------------------------------------------- actions

async function edit(change, target = slot) {
  await attempt(async () => {
    const next = await run("edit", { slot: target, snapshot, change });
    state = next;
    if (next.added) chosen = { path: change.path, node: next.added };
    await redraw();
  });
}

async function act(cmd, args) {
  await attempt(async () => {
    state = await run(cmd, args);
    await redraw();
  });
}

const mayDiscard = async () =>
  !state.dirty || ask("Discard your changes?", "The changes you made have not been saved.", "Discard", "Keep editing");

const FILES = [{ name: "Helix files", extensions: ["hlx", "hls", "hxb"] }];

async function choose(options) {
  if (tauri) return tauri.dialog.open(options);
  return window.prompt("Path"); // Only in the development preview.
}

async function openPath(path) {
  await attempt(async () => {
    state = await run("open", { path });
    slot = { setlist: 0, preset: 0 };
    for (const [setlist, list] of state.document.setlists.entries()) {
      const preset = list.presets.findIndex((p) => !p.empty);
      if (preset >= 0) {
        slot = { setlist, preset };
        break;
      }
    }
    snapshot = 0;
    chosen = null;
    filter = "";
    await redraw(true);
  });
}

const actions = {
  async open() {
    if (!(await mayDiscard())) return;
    const path = await choose({ title: "Open a Helix file", filters: FILES });
    if (path) await openPath(path);
  },
  async openBackup() {
    if (!(await mayDiscard())) return;
    const path = await choose({ title: "Open a backup folder", directory: true });
    if (path) await openPath(path);
  },
  async save() {
    if (!state.document || !state.dirty) return;
    if (state.savedAs) await act("save", {});
    else await actions.saveAs();
  },
  async saveAs() {
    if (!state.document) return;
    const path = await savePath(state.suggested);
    if (path) await act("save", { path });
  },
  undo: () => typing() ? document.execCommand("undo") : act("undo"),
  redo: () => typing() ? document.execCommand("redo") : act("redo"),
  backup: backUp,
  checkForUpdates: () => checkForUpdates(true),
  async quit() {
    if (backingUp) {
      toast("A backup is running. Stop it before quitting.");
      return;
    }
    if (await mayDiscard()) await tauri.core.invoke("quit");
  },
};

function typing() {
  const at = document.activeElement;
  return at && at.matches("input[type=text], input[type=search]") && at.value !== at.defaultValue;
}

async function savePath(name) {
  if (tauri) return tauri.dialog.save({ defaultPath: name });
  return window.prompt("Save as", name);
}

/** With no path, use the HX Edit found in the usual place. */
async function importData(path = null) {
  await attempt(async () => {
    state = await run("importHxEdit", { path });
    models = null;
    await redraw(true);
  });
}

async function importFrom(options) {
  const path = await choose(options);
  if (path) await importData(path);
}

let backingUp = false;
async function backUp() {
  if (backingUp) return;
  const agreed = await ask(
    "Back up your Helix",
    "This copies every preset, setting and impulse response from the Helix to a folder on this computer. It does not change anything on the Helix. Quit HX Edit first, and don’t touch the Helix until it finishes. This has not been tested on a real Helix yet, so make a backup with HX Edit as well.",
    "Choose a folder…",
  );
  if (!agreed) return;
  if (!tauri) return toast("Backing up needs the app, not the preview.");
  const folder = await choose({ title: "Where should the backup go?", directory: true });
  if (!folder) return;
  const box = $("dialog");
  const label = el("p", {}, "Connecting…");
  const meter = el("progress");
  box.replaceChildren(
    el("h2", {}, "Backing up your Helix"), label, meter,
    el("div", { class: "row" }, el("button", {
      onclick: () => {
        label.textContent = "Stopping…";
        tauri.core.invoke("cancel_back_up");
      },
    }, "Stop")),
  );
  box.oncancel = (event) => event.preventDefault();
  box.showModal();
  backingUp = true;
  const stop = await tauri.event.listen("backup-progress", ({ payload }) => {
    label.textContent = payload.label;
    if (payload.total) {
      meter.max = payload.total;
      meter.value = payload.done;
    } else meter.removeAttribute("value");
  });
  let result, failure;
  try {
    result = await tauri.core.invoke("back_up", { folder });
  } catch (error) {
    failure = error;
  }
  stop();
  backingUp = false;
  box.oncancel = null;
  box.close();
  if (failure) return void (await ask("The backup did not finish", String(failure), "OK", "Close"));
  const look = await ask(
    "Backup finished",
    `Saved ${result.presets} presets, ${result.settings} settings and ${result.irs} impulse responses from your ${result.device} (firmware ${result.firmware}).`,
    "Look inside", "Done",
  );
  if (look && (await mayDiscard())) await openPath(result.path);
}

// ----------------------------------------------------------------- drawing

async function redraw(whole = false) {
  const doc = state.document;
  $("save").disabled = !state.dirty;
  $("saveAs").disabled = !doc || doc.kind === "DeviceCopy";
  $("undo").disabled = !state.undo;
  $("redo").disabled = !state.redo;
  $("undo").title = state.undo ? `Undo ${state.undo}` : "";
  $("redo").title = state.redo ? `Redo ${state.redo}` : "";
  $("file").textContent = doc ? `${state.savedAs || doc.file}${state.dirty ? " (not saved)" : ""}` : "";
  const notices = doc ? [...doc.notes] : [];
  if (doc?.kind === "DeviceCopy") notices.unshift("Backup from your Helix, for viewing only. Routing and assignments are not all shown.");
  if (doc && doc.device && doc.device !== "Helix Floor") notices.push(`This file is for ${doc.device}. Rigkeeper is made for Helix Floor.`);
  if (doc && !state.hasData) notices.push("Import the HX Edit data to see model names and change settings.");
  $("notice").hidden = !notices.length;
  $("notice").textContent = notices.join(" ");
  $("main").classList.toggle("single", doc?.kind === "Preset");
  if (!doc) return drawStart();
  if (whole || !$("work")) {
    $("main").replaceChildren(
      el("aside", { id: "list" },
        el("div", { class: "top" },
          doc.setlists.length > 1 && el("select", {
            "aria-label": "Setlist",
            onchange: (e) => pick({ setlist: Number(e.target.value), preset: 0 }),
          }, ...doc.setlists.map((s, i) => el("option", { value: i, selected: i === slot.setlist }, s.name))),
          el("input", { type: "search", placeholder: "Find a preset", "aria-label": "Find a preset", oninput: (e) => { filter = e.target.value; drawList(); } })),
        el("ul", { id: "slots", role: "listbox", tabindex: 0, "aria-label": "Presets", onkeydown: listKeys })),
      el("section", { id: "work" }));
    if (state.hasData && !models) models = await run("browse");
  }
  drawList();
  shown = await run("preset", { slot, snapshot });
  drawPreset();
}

function drawStart() {
  $("main").replaceChildren(el("div", { class: "start" },
    el("h1", {}, "Rigkeeper"),
    el("p", {}, "Edit Helix presets, setlists and backups on your Mac."),
    !state.hasData && el("section", {},
      el("h2", {}, "First, bring in the HX Edit data"),
      el("p", {}, "Model names and settings come from your own copy of HX Edit. Rigkeeper keeps a copy, so it goes on working if you remove HX Edit later."),
      state.hxEdit && el("button", { class: "main", onclick: () => importData() }, "Import from HX Edit"), " ",
      el("button", { onclick: () => importFrom({ title: "Choose HX Edit", filters: [{ name: "HX Edit", extensions: ["app"] }] }) }, "Choose HX Edit…"), " ",
      el("button", { onclick: () => importFrom({ title: "Choose the Contents folder", directory: true }) }, "Choose a Contents folder…")),
    el("section", {},
      el("h2", {}, "Open a file from HX Edit"),
      el("p", {}, "A preset (.hlx), setlist (.hls) or backup (.hxb). The file you open is never changed: you save a copy."),
      el("button", { class: state.hasData ? "main" : null, onclick: actions.open }, "Open…")),
    el("section", {},
      el("h2", {}, "Copy everything off your Helix"),
      el("p", {}, "Connect it by USB to make a backup folder, or look inside one you made."),
      el("button", { onclick: backUp }, "Back up Helix…"), " ",
      el("button", { onclick: actions.openBackup }, "Open a backup folder…"))));
}

async function pick(next) {
  slot = next;
  chosen = null;
  await attempt(() => redraw());
}

function drawList() {
  const wanted = filter.trim().toLowerCase();
  const list = $("slots");
  const scroll = list.scrollTop;
  list.replaceChildren(...state.document.setlists[slot.setlist].presets.flatMap((preset, i) => {
    if (wanted && !`${preset.slot} ${preset.name}`.toLowerCase().includes(wanted)) return [];
    const row = el("li", {
      role: "option",
      class: preset.empty ? "empty" : null,
      "aria-selected": String(i === slot.preset),
      draggable: "true",
      onclick: () => pick({ setlist: slot.setlist, preset: i }),
      ondragstart: (e) => e.dataTransfer.setData("text/slot", i),
    }, el("span", {}, preset.slot), el("span", {}, preset.empty ? "Empty" : preset.name || "Untitled"));
    accept(row, "text/slot", (from) => {
      const preset = Number(from);
      if (preset === i) return;
      const other = { setlist: slot.setlist, preset };
      slot = { setlist: slot.setlist, preset: i };
      act("swap", { slot, with: other });
    });
    return [row];
  }));
  list.scrollTop = scroll;
  list.querySelector("[aria-selected=true]")?.scrollIntoView({ block: "nearest" });
}

function listKeys(event) {
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (!step) return;
  event.preventDefault();
  const preset = slot.preset + step;
  if (state.document.setlists[slot.setlist].presets[preset]) pick({ setlist: slot.setlist, preset });
}

/** Let something of this drag type be dropped on a node. */
function accept(node, type, drop) {
  node.addEventListener("dragover", (e) => {
    if (!e.dataTransfer.types.includes(type)) return;
    e.preventDefault();
    node.classList.add("over");
  });
  node.addEventListener("dragleave", () => node.classList.remove("over"));
  node.addEventListener("drop", (e) => {
    if (!e.dataTransfer.types.includes(type)) return;
    e.preventDefault();
    node.classList.remove("over");
    drop(e.dataTransfer.getData(type));
  });
}

function textField(props, value, commit) {
  const field = el("input", { type: "text", value, ...props });
  field.addEventListener("keydown", (e) => {
    if (e.key === "Enter") field.blur();
    if (e.key === "Escape") {
      field.value = field.defaultValue;
      field.blur();
    }
  });
  field.addEventListener("change", () => field.value !== field.defaultValue && commit(field.value));
  return field;
}

function drawPreset() {
  const work = $("work");
  const single = state.document.kind === "Preset";
  const entry = state.document.setlists[slot.setlist].presets[slot.preset];
  const tools = [
    !single && el("button", { disabled: shown.empty, onclick: () => { copiedName = entry.name; act("copy", { slot }); } }, "Copy"),
    !single && el("button", { disabled: !state.canPaste, onclick: () => replaceWith("Paste", `“${copiedName}”`, () => act("paste", { slot })) }, "Paste"),
    !single && el("button", { onclick: importPreset }, "Import…"),
    el("button", { disabled: shown.empty || state.document.kind === "DeviceCopy", onclick: exportPreset }, "Export…"),
  ];
  if (shown.empty) {
    work.replaceChildren(el("div", { id: "head" }, el("b", {}, entry.name || "Empty slot"), el("span", { class: "gap" }), ...tools),
      el("p", { class: "hint", style: "padding: 0 18px" }, entry.name ? "This preset cannot be shown." : "Paste or import a preset to use this slot."));
    return;
  }
  snapshot = shown.snapshot;
  const scroll = $("detail")?.scrollTop || 0;
  const focus = document.activeElement?.dataset?.focus;
  work.replaceChildren(
    el("div", { id: "head" },
      textField({ id: "name", maxlength: 16, "aria-label": "Preset name" }, shown.name, (name) => edit({ do: "rename", name })),
      el("label", {}, "Tempo", textField({ id: "tempo" }, String(shown.tempo ?? ""), (text) => edit({ do: "tempo", bpm: Number(text) }))),
      el("span", { class: "gap" }), ...tools),
    el("div", { id: "snaps", role: "group", "aria-label": "Snapshots" }, ...shown.snapshots.map((s, i) =>
      el("button", {
        "aria-pressed": String(i === snapshot),
        "data-focus": `snapshot${i}`,
        title: `${i === shown.loadsWith ? "The preset loads with this snapshot. " : ""}Double-click to rename.`,
        onclick: (e) => { if (e.detail < 2 && i !== snapshot) { snapshot = i; attempt(() => redraw()); } },
        ondblclick: () => renameSnapshot(i, s.name),
      }, s.name))),
    el("div", { id: "flow" }, ...shown.paths.map(drawPath)),
    drawDetail());
  $("detail").scrollTop = scroll;
  drawWires();
  // Everything was just rebuilt, so put the keyboard back where it was.
  if (focus) work.querySelector(`[data-focus="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
}

async function replaceWith(verb, what, work) {
  const there = state.document.setlists[slot.setlist].presets[slot.preset];
  if (there.empty || (await ask(`Replace “${there.name}”?`, `${verb} ${what} into slot ${there.slot}. You can undo this.`, "Replace"))) await work();
}

async function importPreset() {
  const path = await choose({ title: "Import a preset", filters: [{ name: "Helix preset", extensions: ["hlx"] }] });
  if (path) await replaceWith("Put", "the preset from the file", () => act("importPreset", { slot, path }));
}

async function exportPreset() {
  const safe = shown.name.replace(/[/\\:*?"<>|]/g, "_");
  const path = await savePath(`${safe}.hlx`);
  if (path) await act("exportPreset", { slot, path });
}

function renameSnapshot(index, was) {
  const button = $("snaps").children[index];
  const field = textField({ maxlength: 10, "aria-label": "Snapshot name", style: "flex:1;min-width:84px" }, was, (name) => edit({ do: "renameSnapshot", index, name }));
  field.addEventListener("blur", () => setTimeout(() => field.isConnected && field.replaceWith(button)));
  button.replaceWith(field);
  field.select();
}

const isChosen = (path, node) => chosen && chosen.path === path && chosen.node === node;
const choosePart = (path, node) => () => { chosen = { path, node }; drawPreset(); };

function drawPath(path) {
  const rows = path.cells.some(([row]) => row === 1) || path.blocks.some((b) => b.row === 1) ? 2 : 1;
  const grid = el("div", { class: "grid", "data-topology": path.topology });
  const at = (row, column, child) => {
    const cell = el("div", { class: "cell", style: `grid-row:${row + 1};grid-column:${column}` }, child);
    grid.append(cell);
    return cell;
  };
  const end = (key, row, column) => {
    const node = path.ends[key];
    if (!node) return;
    const route = node.params.find((p) => p.id === "@input" || p.id === "@output");
    const label = (route?.text || node.name).replace(/ \(.*/, "");
    at(row, column, el("button", {
      class: `end${isChosen(path.path, key) ? " chosen" : ""}`,
      onclick: choosePart(path.path, key),
      title: `${column === 1 ? "Input" : "Output"}: ${route?.text || node.name}`,
    }, label));
  };
  end("inputA", 0, 1);
  end("outputA", 0, 10);
  if (rows === 2 && !path.topology.startsWith("S")) end("inputB", 1, 1);
  if (rows === 2 && !path.topology.endsWith("J")) end("outputB", 1, 10);
  for (const [row, position] of path.cells) {
    if (path.blocks.some((b) => b.row === row && b.position === position)) continue;
    const hole = el("button", {
      class: "hole", "aria-label": `Add a block at position ${position + 1}`,
      onclick: () => openPicker((model, stereo) => edit({ do: "add", path: path.path, row, position, model, stereo })),
    });
    accept(hole, `text/block${path.path}`, (node) => edit({ do: "move", at: { path: path.path, node }, row, position }));
    at(row, position + 2, hole);
  }
  for (const block of path.blocks) {
    const button = el("button", {
      class: `block${block.enabled ? "" : " off"}${isChosen(path.path, block.key) ? " chosen" : ""}`,
      "data-kind": block.category, "data-focus": `${path.path}/${block.key}`, draggable: "true",
      title: `${block.name}${block.enabled ? "" : " (off)"}`,
      onclick: choosePart(path.path, block.key),
      onkeydown: (e) => blockKeys(e, path, block),
      ondragstart: (e) => e.dataTransfer.setData(`text/block${path.path}`, block.key),
    },
      el("small", {}, `${block.categoryName || "Block"}${block.enabled ? "" : ", off"}`),
      el("b", {}, block.name));
    accept(button, `text/block${path.path}`, (node) => node !== block.key &&
      edit({ do: "move", at: { path: path.path, node }, row: block.row, position: block.position }));
    at(block.row, block.position + 2, button);
  }
  const used = path.load === null ? null : Math.round(path.load * 100);
  return el("div", { class: "path", "data-path": path.path },
    el("h3", {}, `Path ${path.path + 1}`,
      used !== null && el("span", { class: `meter${used > 100 ? " full" : ""}`, role: "img", "aria-label": `${used}% of processing power used` }, el("i", { style: `width:${Math.min(used, 100)}%` })),
      used !== null && `${used}% used`),
    grid);
}

function blockKeys(event, path, block) {
  const at = { path: path.path, node: block.key };
  if (event.key === "Backspace" || event.key === "Delete") {
    event.preventDefault();
    chosen = null;
    edit({ do: "remove", at });
  }
  const step = { ArrowLeft: [0, -1], ArrowRight: [0, 1], ArrowUp: [-1, 0], ArrowDown: [1, 0] }[event.key];
  if (step && event.altKey) {
    event.preventDefault();
    chosen = at;
    edit({ do: "move", at, row: block.row + step[0], position: block.position + step[1] });
  }
}

/** Lines between blocks, measured from where the cells ended up. */
function drawWires() {
  for (const holder of document.querySelectorAll(".path")) {
    const path = shown.paths.find((p) => p.path === Number(holder.dataset.path));
    const grid = holder.querySelector(".grid");
    grid.querySelector("svg")?.remove();
    grid.querySelectorAll(".join").forEach((j) => j.remove());
    const width = grid.clientWidth;
    const cell = (width - 148 - 9 * 14) / 8;
    // The middle of the gap before a position.
    const before = (position) => 74 + 7 + position * (cell + 14);
    const y = (row) => 31 + row * 72;
    const lines = [`M37 ${y(0)}H${width - 37}`];
    const lower = path.cells.some(([row]) => row === 1) || path.blocks.some((b) => b.row === 1);
    if (lower) {
      const split = path.topology.startsWith("S") && path.ends.split;
      const join = path.topology.endsWith("J") && path.ends.join;
      const from = split ? before(split.position) : 37;
      const to = join ? before(join.position) : width - 37;
      lines.push(`M${from} ${split ? y(0) : y(1)}V${y(1)}H${to}${join ? `V${y(0)}` : ""}`);
      for (const [node, x, key] of [[split, from, "split"], [join, to, "join"]]) {
        if (node) grid.append(el("button", {
          class: `join${isChosen(path.path, key) ? " chosen" : ""}`, style: `left:${x}px;top:${y(0)}px`,
          title: node.name, "aria-label": node.name, onclick: choosePart(path.path, key),
        }));
      }
    }
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    for (const d of lines) {
      const line = document.createElementNS("http://www.w3.org/2000/svg", "path");
      line.setAttribute("d", d);
      svg.append(line);
    }
    grid.prepend(svg);
  }
}

function drawDetail() {
  const path = chosen && shown.paths.find((p) => p.path === chosen.path);
  const block = path?.blocks.find((b) => b.key === chosen.node);
  const node = block || path?.ends[chosen?.node];
  if (!node) return el("section", { id: "detail" }, el("p", { class: "hint" }, "Choose a block to see its settings, or an empty space to add one."));
  const at = { path: chosen.path, node: chosen.node };
  const facts = block && [
    block.categoryName, block.stereo && "Stereo", block.footswitch && `Footswitch ${block.footswitch}`,
  ].filter(Boolean).join(", ");
  return el("section", { id: "detail" },
    el("div", { class: "title" },
      el("h2", {}, node.name),
      block ? el("span", {}, facts) : el("span", {}, { inputA: "Input", inputB: "Lower input", outputA: "Output", outputB: "Lower output", split: "Split", join: "Merge" }[node.key]),
      el("span", { class: "gap" }),
      block && el("button", { "data-focus": "power", onclick: () => edit({ do: "enabled", at, on: !block.enabled }) }, block.enabled ? "Switch off" : "Switch on"),
      block && !block.cab && el("button", {
        disabled: !models,
        onclick: () => openPicker((model, stereo) => edit({ do: "model", at, model, stereo }), block.category),
      }, "Change model…"),
      block && el("button", { onclick: () => { chosen = null; edit({ do: "remove", at }); } }, "Remove")),
    node.params.length ? el("div", { class: "params" }, ...node.params.map((p) => drawParam(at, p))) : el("p", { class: "hint" }, "This has no settings."),
    block?.cab && el("h4", {}, `Cab: ${block.cab.name}`),
    block?.cab && el("div", { class: "params" }, ...block.cab.params.map((p) => drawParam({ path: at.path, node: block.cab.key }, p))));
}

function drawParam(at, p) {
  const notes = [p.assigned, p.perSnapshot && p.assigned !== "Snapshots" && "Per snapshot"].filter(Boolean).join(", ");
  const label = el("span", { title: `${p.name}${notes ? ` (${notes})` : ""}` }, p.name, notes && el("em", {}, notes));
  const focus = `${at.node}/${p.id}`;
  const set = (value) => edit({ do: "param", at, id: p.id, value });
  if (!p.editable) return el("div", { class: "param" }, label, el("output", {}, p.text));
  if (p.kind === "switch") {
    return el("label", { class: "param" }, label,
      el("span", { class: "switch" }, p.text === "On" || p.text === "Off" ? "" : `${p.text} `,
        el("input", { type: "checkbox", "data-focus": focus, checked: p.value === true, onchange: (e) => set(e.target.checked ? 1 : 0) })));
  }
  if (p.choices) {
    return el("label", { class: "param" }, label,
      el("select", { "data-focus": focus, onchange: (e) => set(Number(e.target.value)) },
        ...p.choices.map(([n, text]) => el("option", { value: n, selected: n === p.value }, text))));
  }
  // Wide ranges such as 20 Hz to 20 kHz are easier to set on a log scale.
  const log = p.min > 0 && p.max / p.min > 50;
  const toSlider = (v) => (log ? Math.log(v / p.min) / Math.log(p.max / p.min) : (v - p.min) / (p.max - p.min)) * 1000;
  const toValue = (s) => (log ? p.min * (p.max / p.min) ** (s / 1000) : p.min + (p.max - p.min) * (s / 1000));
  const text = textField({ "aria-label": `${p.name} value` }, p.text, (typed) => edit({ do: "paramText", at, id: p.id, text: typed }));
  const slider = el("input", {
    type: "range", min: 0, max: 1000, step: "any", "aria-label": p.name, "data-focus": focus, "aria-valuetext": p.text,
    title: "Double-click for the default",
    onkeydown: (e) => {
      const step = { ArrowLeft: -10, ArrowDown: -10, ArrowRight: 10, ArrowUp: 10 }[e.key];
      if (!step) return;
      e.preventDefault();
      slider.value = Number(slider.value) + (e.shiftKey ? step / 10 : step);
      set(toValue(Number(slider.value)));
    },
    oninput: async () => {
      const value = toValue(Number(slider.value));
      const formatted = await run("format", { slot, path: at.path, node: at.node, id: p.id, value }).catch(() => null);
      if (formatted && slider.isConnected) text.value = formatted;
    },
    onchange: () => set(toValue(Number(slider.value))),
    ondblclick: () => set(p.default),
  });
  slider.value = toSlider(p.value);
  return el("div", { class: "param" }, label, slider, text);
}

// ------------------------------------------------------------ model picker

function openPicker(use, start) {
  if (!models?.length) return toast("Import the HX Edit data first to add blocks.");
  const box = $("picker");
  let category = models.find((c) => c.id === start) || models[0];
  const nav = el("nav");
  const list = el("div", { id: "models" });
  const search = el("input", { type: "search", placeholder: "Find a model", "aria-label": "Find a model", oninput: () => draw() });
  const take = (model, stereo) => {
    box.close();
    use(model.id, stereo);
  };
  function draw() {
    const wanted = search.value.trim().toLowerCase();
    nav.replaceChildren(...models.map((c) => el("button", {
      "data-kind": c.id, "aria-pressed": String(!wanted && c === category),
      onclick: () => { category = c; search.value = ""; draw(); },
    }, c.name)));
    const found = wanted
      ? models.flatMap((c) => c.models.filter((m) => `${m.name} ${c.name}`.toLowerCase().includes(wanted)).map((m) => [m, c]))
      : category.models.map((m) => [m, null]);
    list.replaceChildren(...(found.length ? found.map(([m, c]) => el("div", {},
      el("span", {}, m.name, el("small", { class: "hint" }, ` ${[c?.name, m.legacy && "Legacy"].filter(Boolean).join(", ")}`)),
      m.mono && m.stereo
        ? el("button", { "aria-label": `${m.name}, mono`, onclick: () => take(m, false) }, "Mono")
        : el("button", { "aria-label": m.name, onclick: () => take(m, m.stereo) }, "Use"),
      m.mono && m.stereo && el("button", { "aria-label": `${m.name}, stereo`, onclick: () => take(m, true) }, "Stereo")))
      : [el("p", { class: "hint" }, "No models match.")]));
    list.scrollTop = 0;
  }
  draw();
  box.replaceChildren(el("header", {}, search, el("button", { onclick: () => box.close() }, "Cancel")), nav, list);
  box.showModal();
  search.focus();
}

// ----------------------------------------------------------------- updates

const RELEASES = "https://api.github.com/repos/blaiselnelson/hx-edit/releases?per_page=20";

/** [0, 2, 0] from "0.2.0" or "v0.2.0", or null for anything else. */
const versionParts = (text) => /^v?(\d+)\.(\d+)\.(\d+)$/.exec(text)?.slice(1).map(Number) ?? null;

function newer(a, b) {
  const at = [0, 1, 2].find((i) => a[i] !== b[i]);
  return at !== undefined && a[at] > b[at];
}

/** The highest published version. Throws if GitHub can't be asked. */
async function newestRelease() {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), 10000);
  try {
    const reply = await fetch(RELEASES, { signal: stop.signal, credentials: "omit", cache: "no-store" });
    if (!reply.ok) throw new Error(`GitHub answered ${reply.status}`);
    return (await reply.json())
      .filter((r) => !r.draft)
      .map((r) => versionParts(r.tag_name))
      .filter(Boolean)
      .reduce((best, v) => (!best || newer(v, best) ? v : best), null);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * Say so if there is a newer Rigkeeper. The check at startup stays silent
 * when it fails, because the app has to work without the internet.
 */
async function checkForUpdates(asked) {
  if (!tauri) return;
  if (updating) {
    $("update").hidden = false;
    return;
  }
  let mine, latest;
  try {
    mine = await tauri.app.getVersion();
    latest = await newestRelease();
    if (!latest) throw new Error("No releases are listed");
  } catch {
    if (asked) toast("Couldn’t check for updates. Try again later, or look at the project’s Releases page on GitHub.");
    return;
  }
  const version = latest.join(".");
  if (!newer(latest, versionParts(mine))) {
    if (asked) toast(`You have the latest version of Rigkeeper (${mine}).`);
    return;
  }
  if (!asked && localStorage.getItem("skippedVersion") === version) return;
  updateBar(
    `Rigkeeper ${version} is available. You have ${mine}.`,
    ["Install", () => installUpdate(version)],
    ["What’s new", () => showRelease(version)],
    ["Skip this version", () => { localStorage.setItem("skippedVersion", version); $("update").hidden = true; }],
    ["Not now", hideUpdateBar]);
}

// From when an update starts downloading until the app restarts or it fails.
let updating = false;

function updateBar(text, ...buttons) {
  $("update").replaceChildren(
    el("span", {}, text),
    ...buttons.map(([label, onclick], i) => el("button", { class: i ? "" : "main", onclick }, label)));
  $("update").hidden = false;
}
const hideUpdateBar = () => ($("update").hidden = true);
const showRelease = (version) => attempt(() => tauri.core.invoke("show_release", { version }));

/** The Rust side downloads it, checks who signed it and puts it in place. */
async function installUpdate(version) {
  if (updating) return;
  updating = true;
  updateBar(`Downloading Rigkeeper ${version}…`);
  const stop = await tauri.event.listen("update-progress", ({ payload }) => {
    if (payload !== null) updateBar(payload < 100 ? `Downloading Rigkeeper ${version}… ${payload}%` : `Installing Rigkeeper ${version}…`);
  });
  try {
    await tauri.core.invoke("install_update", { version });
  } catch (error) {
    updating = false;
    updateBar(`Rigkeeper ${version} wasn’t installed, so you can keep using this version. ${error}`,
      ["Download it yourself", () => showRelease(version)],
      ["Not now", hideUpdateBar]);
    return;
  } finally {
    stop();
  }
  updateBar(`Rigkeeper ${version} is installed. Restart to start using it.`,
    ["Restart", restart],
    ["Later", hideUpdateBar]);
}

async function restart() {
  if (await mayDiscard()) await attempt(() => tauri.core.invoke("restart"));
}

// ------------------------------------------------------------------- start

document.addEventListener("click", (event) => {
  const name = event.target.closest?.("[data-act]")?.dataset.act;
  if (name) actions[name]();
});
window.addEventListener("resize", () => shown && !shown.empty && $("flow") && drawWires());
tauri?.event.listen("menu", ({ payload }) => {
  // A dialog that is open has to be answered first.
  if (document.querySelector("dialog[open]") && payload !== "quit") return;
  actions[payload]?.();
});
attempt(async () => {
  state = await run("state");
  await redraw(true);
});
checkForUpdates(false);
