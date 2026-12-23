"use strict";

// The questions the window asks before anything could be lost.

const test = require("node:test");
const assert = require("node:assert/strict");
const { start, settle, EMPTY } = require("./window.js");

const fetch = async () => {
  throw new TypeError("Load failed");
};
// Unsaved changes, on the start page so that no preset has to be drawn.
const unsaved = (command) => (command === "state" ? { ...EMPTY, dirty: true } : undefined);

test("quitting with unsaved changes asks first", async () => {
  const app = await start({ fetch, invoke: unsaved });
  await app.menu("quit");
  assert.match(app.$("dialog").textContent, /have not been saved/);
  assert.equal(app.called("quit").length, 0);
  await app.click("dialog", "Keep editing");
  assert.equal(app.called("quit").length, 0);
  await app.menu("quit");
  await app.click("dialog", "Discard");
  assert.equal(app.called("quit").length, 1);
});

test("quitting with nothing to lose does not ask", async () => {
  const app = await start({ fetch });
  await app.menu("quit");
  assert.equal(app.called("quit").length, 1);
});

test("opening another file over unsaved changes asks first", async () => {
  const app = await start({ fetch, invoke: unsaved, picks: ["/other.hls"] });
  await app.menu("open");
  await app.click("dialog", "Keep editing");
  assert.equal(app.called("openPanel").length, 0);
  assert.equal(app.called("open").length, 0);
});

test("a file that will not open says why", async () => {
  const app = await start({
    fetch,
    picks: ["/bad.hls"],
    invoke: (command) => (command === "open" ? Promise.reject("This setlist file is damaged.") : undefined),
  });
  await app.menu("open");
  assert.equal(app.$("toast").hidden, false);
  assert.equal(app.$("toast").textContent, "This setlist file is damaged.");
});

async function backingUp() {
  let finish;
  const app = await start({
    fetch,
    picks: ["/backups"],
    invoke: (command) => (command === "back_up" ? new Promise((yes, no) => (finish = { yes, no })) : undefined),
  });
  app.$("main").click("Back up Helix…");
  await settle();
  assert.equal(app.called("back_up").length, 0, "not before the person agrees");
  await app.click("dialog", "Choose a folder…");
  assert.deepEqual(app.called("back_up").map((a) => a.folder), ["/backups"]);
  return { app, finish };
}

test("a backup shows its progress, blocks quitting, and reports what it saved", async () => {
  const { app, finish } = await backingUp();
  app.progress({ done: 5, total: 1024, label: "Preset Lead" });
  assert.match(app.$("dialog").textContent, /Preset Lead/);
  await app.menu("quit");
  assert.equal(app.called("quit").length, 0);
  assert.match(app.$("toast").textContent, /Stop it before quitting/);
  await app.click("dialog", "Stop");
  assert.equal(app.called("cancel_back_up").length, 1);
  finish.yes({ path: "/b", device: "Helix Floor", firmware: "3.80", presets: 900, irs: 12, settings: 150 });
  await settle();
  assert.match(app.$("dialog").textContent, /Saved 900 presets, 150 settings and 12 impulse responses/);
  await app.click("dialog", "Done");
  await app.menu("quit");
  assert.equal(app.called("quit").length, 1);
});

test("a backup that fails is never reported as finished", async () => {
  const { app, finish } = await backingUp();
  finish.no("usb error: device disconnected");
  await settle();
  const said = app.$("dialog").textContent;
  assert.match(said, /did not finish/);
  assert.match(said, /device disconnected/);
  assert.doesNotMatch(said, /Saved/);
});
