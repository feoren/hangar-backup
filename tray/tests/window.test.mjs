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

const JOBS = [
  { id: 1, name: "Documents", active: true, running: false, waiting: false, last: "succeeded" },
  { id: 2, name: "Photos", active: true, running: false, waiting: false, last: null },
  { id: 3, name: "Old", active: false, running: false, waiting: false, last: null },
];
const withJobs = (window, jobs, extra = {}) =>
  show(window, [], { journal: { jobs, runs: [], can_start: true }, ...extra });
const disabled = (button) => button.getAttribute("aria-disabled") === "true";

test("the button starts every job that is switched on, the small ones one alone", () => {
  const { window, document, sent } = page();
  withJobs(window, JOBS);
  const start = document.getElementById("start");
  assert.equal(start.hidden, false);
  start.click();
  assert.deepEqual(sent.splice(0), ["start:1", "start:2"]);
  const small = [...document.querySelectorAll("#jobs button")];
  assert.deepEqual(
    small.map((button) => button.getAttribute("aria-label")),
    ["Back up Documents now", "Back up Photos now"],
  );
  small[1].click();
  assert.deepEqual(sent, ["start:2"]);
});

test("what runs, waits or was asked for is not started again", () => {
  const { window, document, sent } = page();
  const jobs = [
    { ...JOBS[0], running: true },
    { ...JOBS[1], waiting: true },
    { ...JOBS[1], id: 4 },
  ];
  withJobs(window, jobs, { status: "running", asked: [4] });
  const badges = [...document.querySelectorAll("#jobs .badge")].map((badge) => badge.textContent);
  assert.deepEqual(badges, ["running now", "waiting", "starting"]);
  const buttons = [document.getElementById("start"), ...document.querySelectorAll("#jobs button")];
  for (const button of buttons) {
    assert.ok(disabled(button));
    button.click();
  }
  assert.deepEqual(sent, []);
});

test("one job needs no button of its own", () => {
  const { window, document, sent } = page();
  withJobs(window, [JOBS[0], JOBS[2]]);
  assert.equal(document.querySelectorAll("#jobs button").length, 0);
  document.getElementById("start").click();
  assert.deepEqual(sent, ["start:1"]);
});

test("no start is offered without an agent that takes it, or without a job", () => {
  const { window, document } = page();
  const start = document.getElementById("start");
  withJobs(window, JOBS, { status: "idle" });
  assert.equal(start.hidden, true);
  // An agent of an earlier version.
  show(window, [], { journal: { jobs: JOBS, runs: [] } });
  assert.equal(start.hidden, true);
  assert.equal(document.querySelectorAll("#jobs button").length, 0);
  withJobs(window, [JOBS[2]]);
  assert.equal(start.hidden, true);
});

test("a wish that came to nothing is explained", () => {
  const { window, document } = page();
  for (const note of ["noteSoon", "noteHooksSoon", "noteUnknown", "noteFailed"]) {
    withJobs(window, JOBS, { note: [2, note] });
    assert.equal(document.getElementById("note").textContent, `Photos: ${TEXTS.en[note]}`);
    withJobs(window, [JOBS[0]], { note: [1, note] });
    assert.equal(document.getElementById("note").textContent, TEXTS.en[note]);
  }
  withJobs(window, JOBS);
  assert.equal(document.getElementById("note").textContent, "");
});

test("the keyboard stays on the button of a job when the list is drawn anew", () => {
  const { window, document } = page();
  withJobs(window, JOBS);
  document.querySelector('[data-job="2"]').focus();
  withJobs(window, JOBS, { asked: [2] });
  assert.equal(document.activeElement.dataset.job, "2");
  assert.ok(disabled(document.activeElement));
});

test("the state is a heading, and what changes it is spoken", () => {
  const { window, document } = page();
  show(window, []);
  const heading = document.querySelector("h1:not([role])");
  assert.notEqual(heading.textContent, "");
  assert.equal(document.querySelector("[role=status]").textContent, heading.textContent);
});

test("no runs: the chart and the list make room for a word about it", () => {
  const { window, document } = page();
  show(window, []);
  assert.equal(document.getElementById("runs-card").hidden, true);
  assert.equal(document.getElementById("empty").hidden, false);
  assert.equal(document.getElementById("last").textContent, "No backup yet");
});

test("the newest runs are in sight and the older ones unfold", () => {
  const { window, document } = page();
  const runs = [1, 2, 3, 4, 5, 6].map((at) => run("succeeded", { ended: 1000 + at, files: at }));
  show(window, runs);
  assert.equal(document.querySelectorAll("#runs li").length, 4);
  assert.equal(document.querySelectorAll("#older-runs li").length, 2);
  // Kind, duration and files are there to be read, not only under the mouse.
  assert.match(document.querySelector("#runs li").textContent, /Full, .*Files: 6/);
  assert.equal(document.getElementById("older").hidden, false);
  show(window, runs.slice(0, 4));
  assert.equal(document.getElementById("older").hidden, true);
});

test("the line above the chart counts what it shows, and no cancelled run", () => {
  const { window, document } = page();
  const figures = document.getElementById("figures");
  const states = ["cancelled", "failed", "warnings", "succeeded"];
  show(
    window,
    states.map((state) => run(state, { bytes_uploaded: 1_000_000 })),
  );
  assert.match(figures.textContent, /^2 of 3 succeeded, 4\sMB new$/);
  show(window, [run("cancelled", { bytes_uploaded: 1_000_000 })]);
  assert.match(figures.textContent, /^1\sMB new$/);
  // Only the runs of the chart.
  show(
    window,
    Array.from({ length: 40 }, () => run("succeeded", { bytes_uploaded: 1_000_000 })),
  );
  assert.match(figures.textContent, /^30 of 30 succeeded, 30\sMB new$/);
});

test("a cancelled run has its own column and badge", () => {
  const { window, document } = page();
  show(window, [run("cancelled", { ended: 1100 }), run("failed")]);
  const columns = [...document.querySelectorAll("#chart .column")].map((made) => made.className);
  assert.deepEqual(columns, ["column cancelled", "column failed"]);
  const badges = [...document.querySelectorAll("#runs .badge")].map((badge) => badge.textContent);
  assert.deepEqual(badges.sort(), ["Cancelled", "Failed"]);
});

test("the style sheet knows every state of a run", () => {
  const css = readFileSync(new URL("../src/window/window.css", import.meta.url), "utf8");
  for (const state of ["succeeded", "warnings", "failed", "cancelled", "running"]) {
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

test("the German texts call a backup a backup", () => {
  const texts = JSON.parse(readFileSync(new URL("../src/window/texts.json", import.meta.url)));
  for (const [key, text] of Object.entries(texts.de)) {
    assert.ok(!text.includes("Sicherung"), `${key}: ${text}`);
  }
});

const paused = (window, pause, extra = {}) =>
  show(window, [], {
    journal: { jobs: JOBS, runs: [], can_start: true, can_pause: true, pause },
    ...extra,
  });

test("the computer is paused with one of three fixed choices", () => {
  const { window, document, sent } = page();
  paused(window, null);
  assert.equal(document.getElementById("pausing").hidden, false);
  assert.equal(document.getElementById("paused").hidden, true);
  assert.equal(document.getElementById("t-pause").textContent, "Pause backups");
  for (const id of ["pause-hour", "pause-morning", "pause-open"]) {
    assert.notEqual(document.getElementById(id).textContent, "");
    document.getElementById(id).click();
  }
  assert.deepEqual(sent, ["pause:hour", "pause:morning", "pause:open"]);
});

test("a paused computer offers to go on and nothing to start", () => {
  const { window, document, sent } = page();
  paused(window, { until: 90000 }, { asked: [] });
  assert.match(document.getElementById("paused-until").textContent, /^Paused until /);
  assert.equal(document.getElementById("pausing").hidden, true);
  assert.equal(document.getElementById("start").hidden, true);
  assert.equal(document.querySelectorAll("#jobs button").length, 0);
  // A job that is switched off stays that, and the others are not called so.
  const lines = [...document.querySelectorAll("#jobs .sub")].map((line) => line.textContent);
  assert.equal(lines.filter((line) => line.includes("switched off")).length, 1);
  assert.ok(document.body.hasAttribute("data-paused"));
  document.getElementById("resume").click();
  assert.deepEqual(sent, ["resume"]);
  paused(window, { until: null });
  assert.equal(document.getElementById("paused-until").textContent, "Paused until you resume");
});

test("no pause is offered or shown without an agent that takes it", () => {
  const { window, document } = page();
  const hidden = (id) => document.getElementById(id).hidden;
  withJobs(window, JOBS);
  assert.ok(hidden("pausing") && hidden("paused"));
  paused(window, null, { status: "idle" });
  assert.ok(hidden("pausing") && hidden("paused"));
  paused(window, { until: null }, { status: "idle" });
  assert.ok(hidden("paused"));
  assert.equal(document.body.hasAttribute("data-paused"), false);
});

test("a pause that came to nothing is explained without the name of a job", () => {
  const { window, document } = page();
  paused(window, null, { note: [0, "notePauseFailed"] });
  assert.equal(document.getElementById("note").textContent, TEXTS.en.notePauseFailed);
});
