"use strict";

// Runs the real app.js against a small stand-in for a browser window and for
// the Rust side. It knows only what app.js uses. It does no layout, so it
// can't tell whether anything looks right.

const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "../ui/app.js"), "utf8");
const PAGE = fs.readFileSync(path.join(__dirname, "../ui/index.html"), "utf8");

class Element {
  constructor(tag, id = "") {
    Object.assign(this, { tag, id, hidden: false, disabled: false, open: false, value: "" });
    this.children = [];
    this.handlers = {};
    this.attributes = {};
    this.dataset = {};
    this.classList = { toggle() {}, add() {}, remove() {} };
  }
  get textContent() {
    return this.children.map((c) => (typeof c === "string" ? c : c.textContent)).join(" ");
  }
  set textContent(text) {
    this.children = [text];
  }
  append(...children) {
    this.children.push(...children);
  }
  replaceChildren(...children) {
    this.children = children;
  }
  setAttribute(name, value) {
    this.attributes[name] = value;
    if (name === "id") this.id = value;
  }
  removeAttribute(name) {
    delete this.attributes[name];
  }
  addEventListener(name, handler) {
    this.handlers[name] = handler;
  }
  showModal() {
    this.open = true;
  }
  close() {
    this.open = false;
  }
  all() {
    return this.children.flatMap((c) => (c instanceof Element ? [c, ...c.all()] : []));
  }
  button(text) {
    const found = this.all().find((e) => e.tag === "button" && e.textContent === text);
    if (!found) throw new Error(`no "${text}" button in: ${this.textContent}`);
    return found;
  }
  click(text) {
    return this.button(text).handlers.click();
  }
}

/** Let everything that is ready to run do so. */
const settle = async () => {
  for (let i = 0; i < 20; i++) await new Promise(setImmediate);
};

const EMPTY = { document: null, dirty: false, hasData: true, hxEdit: null, undo: null, redo: null };

/**
 * Start the app.
 * - version: the one installed.
 * - fetch: stands in for the internet.
 * - invoke: answers what the Rust side would; return undefined for the default.
 * - picks: what the person picks in each open or save panel, in order.
 */
async function start({ version = "0.2.0", fetch, invoke = () => undefined, picks = [], stored = {} } = {}) {
  const elements = new Map();
  for (const [, tag, id, rest] of PAGE.matchAll(/<(\w+)[^>]*?\bid="(\w+)"([^>]*)>/g)) {
    elements.set(id, new Element(tag, id));
    elements.get(id).hidden = /\bhidden\b/.test(rest);
  }
  const calls = [];
  const listeners = {};
  const fetched = [];
  const panel = (kind) => async (options) => {
    calls.push([kind, options]);
    return picks.shift() ?? null;
  };
  const context = {
    console, AbortController, clearTimeout,
    // Nothing here should keep the test waiting for real time to pass.
    setTimeout: (work, after) => setTimeout(work, after).unref(),
    fetch: async (url, options) => {
      fetched.push(url);
      return fetch(url, options);
    },
    localStorage: { getItem: (key) => stored[key] ?? null, setItem: (key, value) => (stored[key] = value) },
    document: {
      activeElement: null,
      addEventListener() {},
      createElement: (tag) => new Element(tag),
      getElementById(id) {
        const drawn = [...elements.values()].flatMap((e) => e.all()).find((e) => e.id === id);
        return drawn ?? elements.get(id) ?? null;
      },
      querySelector: (what) => {
        if (what !== "dialog[open]") throw new Error(`not simulated: ${what}`);
        return [...elements.values()].find((e) => e.tag === "dialog" && e.open) ?? null;
      },
    },
    addEventListener() {},
    __TAURI__: {
      app: { getVersion: async () => version },
      core: {
        async invoke(name, args) {
          calls.push([name === "run" ? args.command.cmd : name, name === "run" ? args.command : args]);
          const answer = await invoke(name === "run" ? args.command.cmd : name, args);
          return answer !== undefined ? answer : name === "run" ? { ...EMPTY } : null;
        },
      },
      dialog: { open: panel("openPanel"), save: panel("savePanel") },
      event: {
        async listen(name, handler) {
          listeners[name] = handler;
          return () => delete listeners[name];
        },
      },
    },
  };
  context.window = context;
  vm.runInNewContext(SOURCE, context, { filename: "app.js" });
  await settle();
  return {
    $: (id) => context.document.getElementById(id),
    calls, fetched, stored,
    called: (name) => calls.filter(([n]) => n === name).map(([, args]) => args),
    async menu(name) {
      listeners.menu({ payload: name });
      await settle();
    },
    progress: (payload) => listeners["backup-progress"]({ payload }),
    updateProgress: (payload) => listeners["update-progress"]({ payload }),
    async click(box, text) {
      context.document.getElementById(box).click(text);
      await settle();
    },
  };
}

module.exports = { start, settle, EMPTY };
