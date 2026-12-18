// Tests of the script of the status window with `node --test tray/tests`. It runs in the DOM of
// happy-dom, which the web interface already uses for its tests, so nothing new is installed.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { Window } from "../../web/node_modules/happy-dom/lib/index.js";

const SOURCE = readFileSync(new URL("../src/window/window.js", import.meta.url), "utf8");
const HTML = readFileSync(new URL("../src/window/index.html", import.meta.url), "utf8");
const TEXTS = JSON.parse(
  readFileSync(new URL("../src/window/texts.json", import.meta.url), "utf8"),
);

/** A fresh page with the script loaded, and the messages it sends to the icon. */
function page() {
  const window = new Window();
  window.document.write(HTML.replace(/<script[^>]*><\/script>/, ""));
  const sent = [];
  window.ipc = { postMessage: (message) => sent.push(message) };
  new Function("window", "document", "Intl", SOURCE)(window, window.document, Intl);
  return { window, document: window.document, sent };
}

const run = (state, extra = {}) => ({
  job: 1,
  state,
  kind: "full",
  started: 1000,
  ended: 1090,
  files: 3,
  files_skipped: 0,
  bytes_uploaded: 2000,
  ...extra,
});

const show = (window, runs, extra = {}) =>
  window.show({
    language: "en",
    texts: TEXTS.en,
    status: "saved",
    statusText: "Everything is backed up",
    now: 5000,
    journal: {
      jobs: [{ id: 1, name: "Documents", active: true, running: false, last: null }],
      runs,
    },
    ...extra,
  });

test("the page tells the icon that it is ready", () => {
  const { window, sent } = page();
  window.dispatchEvent(new window.Event("DOMContentLoaded"));
  assert.deepEqual(sent, ["ready"]);
});

test("Escape asks the icon to close the window, other keys do not", () => {
  const { window, sent } = page();
  window.dispatchEvent(new window.KeyboardEvent("keydown", { key: "a" }));
  assert.deepEqual(sent, []);
  window.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape" }));
  assert.deepEqual(sent, ["close"]);
});

test("cancelled runs are not counted among the runs, neither as success nor as failure", () => {
  const { window, document } = page();
  show(window, [
    run("succeeded"),
    run("warnings"),
    run("failed"),
    run("cancelled"),
    run("cancelled"),
  ]);
  assert.equal(document.getElementById("success").textContent, "2 of 3");
});

test("only cancelled runs leave the count at zero", () => {
  const { window, document } = page();
  show(window, [run("cancelled")]);
  assert.equal(document.getElementById("success").textContent, "0");
});

test("no runs: nothing counted and the chart hidden", () => {
  const { window, document } = page();
  show(window, []);
  assert.equal(document.getElementById("success").textContent, "0");
  assert.equal(document.getElementById("chart-card").hidden, true);
  assert.equal(document.getElementById("empty").hidden, false);
});

test("a cancelled run has its own column and badge, and the legend lists it", () => {
  const { window, document } = page();
  show(window, [run("cancelled", { ended: 1100 }), run("failed")]);
  const columns = [...document.querySelectorAll("#chart .column")].map(
    (column) => column.className,
  );
  assert.deepEqual(columns, ["column cancelled", "column failed"]);
  const legend = [...document.querySelectorAll("#legend li")].map((item) => item.className);
  assert.deepEqual(legend, ["succeeded", "warnings", "failed", "cancelled"]);
  const badges = [...document.querySelectorAll("#runs .badge")].map((badge) => badge.textContent);
  assert.deepEqual(badges.sort(), ["Cancelled", "Failed"]);
});

test("the legend and the style sheet know every state of a run", () => {
  const css = readFileSync(new URL("../src/window/window.css", import.meta.url), "utf8");
  for (const state of ["succeeded", "warnings", "failed", "cancelled"]) {
    assert.match(css, new RegExp(`\\.legend \\.${state}::before|\\.legend li::before`), state);
    assert.match(css, new RegExp(`\\.badge\\.${state}`), state);
  }
  assert.match(css, /\.column\.cancelled span\s*\{\s*background: var\(--mark-cancel\)/);
  assert.doesNotMatch(css, /\.column\.failed span,\s*\.column\.cancelled/);
});

test("a stale running flag is not shown when the agent does not run", () => {
  const { window, document } = page();
  const journal = {
    jobs: [{ id: 1, name: "Documents", active: true, running: true, last: "succeeded" }],
    runs: [],
  };
  show(window, [], { journal, status: "idle" });
  assert.equal(document.querySelector("#jobs .badge").className, "badge succeeded");
});

test("a language tag that Intl refuses falls back to English", () => {
  const { window, document } = page();
  show(window, [run("succeeded")], { language: "not a tag!!" });
  assert.equal(document.documentElement.lang, "en");
});

test("names from the journal stay text and are never markup", () => {
  const { window, document } = page();
  const journal = {
    jobs: [
      { id: 1, name: "<img src=x onerror=alert(1)>", active: true, running: false, last: null },
    ],
    runs: [],
  };
  show(window, [], { journal });
  assert.equal(document.querySelector("#jobs img"), null);
  assert.equal(document.querySelector("#jobs .name").textContent, "<img src=x onerror=alert(1)>");
});
