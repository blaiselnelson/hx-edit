"use strict";

// The update check. GitHub's answers here are made up.

const test = require("node:test");
const assert = require("node:assert/strict");
const { start, settle, EMPTY } = require("./window.js");

const releases = (...tags) => async () => ({
  ok: true,
  json: async () => tags.map((t) => (typeof t === "string" ? { tag_name: t, draft: false } : t)),
});
const offline = async () => {
  throw new TypeError("Load failed");
};

test("a newer release is offered, with both versions named", async () => {
  const app = await start({ fetch: releases("v0.2.0", "v0.3.0", "v0.1.0") });
  assert.equal(app.$("update").hidden, false);
  assert.match(app.$("update").textContent, /Rigkeeper 0\.3\.0 is available\. You have 0\.2\.0\./);
  await app.click("update", "What’s new");
  assert.deepEqual(app.called("show_release").map((a) => a.version), ["0.3.0"]);
});

test("versions are compared as numbers, not as text", async () => {
  for (const [mine, latest, offered] of [
    ["0.9.0", "v0.10.0", true], ["0.10.0", "v0.9.9", false], ["1.0.0", "v0.99.99", false],
    ["0.2.9", "v0.2.10", true], ["0.2.0", "v0.2.0", false], ["0.2.0", "0.2.1", true],
  ]) {
    const app = await start({ version: mine, fetch: releases(latest) });
    assert.equal(!app.$("update").hidden, offered, `${mine} and ${latest}`);
  }
});

test("with no newer release it is silent, unless the person asked", async () => {
  const app = await start({ fetch: releases("v0.2.0", "v0.1.0") });
  assert.equal(app.$("update").hidden, true);
  assert.equal(app.$("toast").hidden, true);
  await app.menu("checkForUpdates");
  assert.equal(app.$("toast").textContent, "You have the latest version of Rigkeeper (0.2.0).");
});

test("drafts and tags that are not plain versions are ignored", async () => {
  const app = await start({
    fetch: releases({ tag_name: "v9.0.0", draft: true }, "v8.0.0-beta", "nightly", "v7.0.0/../../evil", "v0.2.0"),
  });
  assert.equal(app.$("update").hidden, true);
});

// The app has to go on working without the internet.
for (const [what, fetch] of Object.entries({
  "no internet": offline,
  "an error from GitHub": async () => ({ ok: false, status: 403, json: async () => ({ message: "rate limited" }) }),
  "a private or missing repository": async () => ({ ok: false, status: 404, json: async () => ({}) }),
  "an answer that is not JSON": async () => ({ ok: true, json: async () => JSON.parse("<html>") }),
  "an answer of the wrong shape": async () => ({ ok: true, json: async () => ({ message: "hello" }) }),
  "no releases": releases(),
})) {
  test(`${what}: silent at the start, explained when asked, and the app still opens`, async () => {
    const app = await start({ fetch });
    assert.equal(app.$("update").hidden, true);
    assert.equal(app.$("toast").hidden, true);
    assert.match(app.$("main").textContent, /Open a file from HX Edit/);
    await app.menu("checkForUpdates");
    assert.equal(app.$("toast").hidden, false);
    assert.match(app.$("toast").textContent, /Couldn’t check for updates/);
  });
}

test("the window opens without waiting for GitHub", async () => {
  const app = await start({ fetch: () => new Promise(() => {}) });
  assert.match(app.$("main").textContent, /Open a file from HX Edit/);
  assert.equal(app.$("toast").hidden, true);
});

test("a skipped version stays quiet until there is a newer one or the person asks", async () => {
  const stored = {};
  let app = await start({ fetch: releases("v0.3.0"), stored });
  await app.click("update", "Skip this version");
  assert.equal(app.$("update").hidden, true);

  app = await start({ fetch: releases("v0.3.0"), stored });
  assert.equal(app.$("update").hidden, true);
  await app.menu("checkForUpdates");
  assert.equal(app.$("update").hidden, false);

  app = await start({ fetch: releases("v0.4.0"), stored });
  assert.equal(app.$("update").hidden, false);
});

test("“Not now” asks again next time", async () => {
  const stored = {};
  let app = await start({ fetch: releases("v0.3.0"), stored });
  await app.click("update", "Not now");
  assert.equal(app.$("update").hidden, true);
  app = await start({ fetch: releases("v0.3.0"), stored });
  assert.equal(app.$("update").hidden, false);
});

test("it asks only GitHub, and the app’s settings allow that", async () => {
  const app = await start({ fetch: releases("v0.2.0") });
  assert.deepEqual([...new Set(app.fetched.map((url) => new URL(url).origin))], ["https://api.github.com"]);
  const settings = require("../app/tauri.conf.json");
  assert.match(settings.app.security.csp, /connect-src [^;]*https:\/\/api\.github\.com/);
  assert.match(settings.version, /^\d+\.\d+\.\d+$/, "or the app could not compare its own version");
});

// Installing. Downloading and checking signatures is tested on the Rust side.
const offer = releases("v0.3.0");

test("nothing is installed until the person agrees, and restarting is up to them", async () => {
  let finish;
  const app = await start({
    fetch: offer,
    invoke: (name) => (name === "install_update" ? new Promise((done) => (finish = done)) : undefined),
  });
  assert.equal(app.called("install_update").length, 0);
  await app.click("update", "Install");
  assert.deepEqual(app.called("install_update").map((a) => a.version), ["0.3.0"]);
  assert.match(app.$("update").textContent, /Downloading Rigkeeper 0\.3\.0/);
  app.updateProgress(40);
  assert.match(app.$("update").textContent, /40%/);

  // Asking again partway through must not start a second download.
  await app.menu("checkForUpdates");
  assert.match(app.$("update").textContent, /40%/);
  assert.equal(app.called("install_update").length, 1);

  finish(null);
  await settle();
  assert.match(app.$("update").textContent, /0\.3\.0 is installed\. Restart/);
  assert.equal(app.called("restart").length, 0);
  await app.click("update", "Later");
  assert.equal(app.$("update").hidden, true);
  await app.menu("checkForUpdates");
  await app.click("update", "Restart");
  assert.equal(app.called("restart").length, 1);
});

test("restarting with unsaved changes asks first", async () => {
  const app = await start({
    fetch: offer,
    invoke: (name) => (name === "state" ? { ...EMPTY, dirty: true } : undefined),
  });
  await app.click("update", "Install");
  app.click("update", "Restart");
  await settle();
  assert.match(app.$("dialog").textContent, /have not been saved/);
  await app.click("dialog", "Keep editing");
  assert.equal(app.called("restart").length, 0);
});

test("an update that fails says so, leaves the app usable and can be tried again", async () => {
  const app = await start({
    fetch: offer,
    invoke: async (name) => {
      if (name === "install_update") throw "The signature is wrong.";
    },
  });
  await app.click("update", "Install");
  assert.match(app.$("update").textContent, /wasn’t installed.*The signature is wrong\./);
  assert.match(app.$("main").textContent, /Open a file from HX Edit/);
  await app.click("update", "Download it yourself");
  assert.deepEqual(app.called("show_release").map((a) => a.version), ["0.3.0"]);
  await app.menu("checkForUpdates");
  await app.click("update", "Install");
  assert.equal(app.called("install_update").length, 2);
});
