// Draws what the icon sends: `show` is called with the state and the journal of the agent.
"use strict";

const STATES = ["succeeded", "warnings", "failed", "cancelled"];
let texts = {};
let language = "en";
let drawn = "";

const $ = (id) => document.getElementById(id);
const number = (value) => new Intl.NumberFormat(language).format(value);
const say = (key, values = {}) =>
  (texts[key] ?? key).replace(/\{(\w+)\}/g, (_, name) =>
    typeof values[name] === "number" ? number(values[name]) : String(values[name] ?? ""),
  );

function element(tag, className, text) {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text !== undefined) made.textContent = text;
  return made;
}

function bytes(value) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let size = value;
  let unit = 0;
  while (size >= 1000 && unit < units.length - 1) {
    size /= 1000;
    unit += 1;
  }
  const digits = unit === 0 || size >= 100 ? 0 : 1;
  return `${new Intl.NumberFormat(language, { maximumFractionDigits: digits }).format(size)} ${units[unit]}`;
}

function ago(seconds, now) {
  const past = Math.max(0, now - seconds);
  const format = new Intl.RelativeTimeFormat(language, { numeric: "auto" });
  for (const [size, unit] of [
    [86400, "day"],
    [3600, "hour"],
    [60, "minute"],
  ]) {
    if (past >= size) return format.format(-Math.floor(past / size), unit);
  }
  return format.format(0, "minute");
}

const when = (seconds) =>
  new Intl.DateTimeFormat(language, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(new Date(seconds * 1000));

function duration(seconds) {
  const whole = Math.max(0, Math.round(seconds));
  const parts = [Math.floor(whole / 3600), Math.floor(whole / 60) % 60, whole % 60];
  const shown = parts[0] === 0 ? parts.slice(1) : parts;
  return shown.map((part, index) => (index === 0 ? part : String(part).padStart(2, "0"))).join(":");
}

const fill = (list, items) => list.replaceChildren(...items);

/** A language tag that `Intl` refuses falls back to English instead of leaving the window empty. */
function usable(tag) {
  try {
    return Intl.getCanonicalLocales(tag)[0] ?? "en";
  } catch {
    return "en";
  }
}

/** The icon calls this every two seconds; only a change draws anew, so tooltips and screen readers keep their place. */
function show(data) {
  const key = JSON.stringify({ ...data, now: Math.floor(data.now / 60) });
  if (key === drawn) return;
  drawn = key;
  texts = data.texts;
  language = usable(data.language);
  document.documentElement.lang = language;
  document.body.dataset.status = data.status;
  if ($("state").textContent !== data.statusText) $("state").textContent = data.statusText;
  for (const [id, key] of [
    ["t-last", "last"],
    ["t-success", "success"],
    ["t-new", "newData"],
    ["t-chart", "chart"],
    ["t-jobs", "jobs"],
    ["t-runs", "runs"],
    ["manage", "manage"],
    ["empty", "empty"],
  ]) {
    $(id).textContent = say(key);
  }
  const journal = data.journal ?? { jobs: [], runs: [] };
  const names = new Map(journal.jobs.map((job) => [job.id, job.name]));
  const runs = [...journal.runs].reverse();
  // A run that somebody cancelled is neither a success nor a failure, so it is not counted at all.
  const counted = runs.filter((run) => run.state !== "cancelled");
  const good = counted.filter((run) => run.state === "succeeded" || run.state === "warnings");
  $("last").textContent = runs.length === 0 ? say("never") : ago(runs[0].ended, data.now);
  $("success").textContent =
    counted.length === 0 ? "0" : say("of", { good: good.length, all: counted.length });
  $("new").textContent = bytes(runs.reduce((sum, run) => sum + run.bytes_uploaded, 0));

  $("chart-card").hidden = runs.length === 0;
  const shown = journal.runs.slice(-30);
  const most = Math.max(1, ...shown.map((run) => run.bytes_uploaded));
  fill(
    $("chart"),
    shown.map((run) => {
      const column = element("div", `column ${run.state}`);
      const label = `${names.get(run.job) ?? `#${run.job}`}, ${when(run.ended)}: ${bytes(run.bytes_uploaded)}, ${say(run.state)}`;
      column.setAttribute("role", "listitem");
      column.setAttribute("aria-label", label);
      column.title = label;
      const bar = element("span");
      bar.style.height = `${Math.max(3, (run.bytes_uploaded / most) * 100)}%`;
      column.append(bar);
      return column;
    }),
  );
  fill(
    $("legend"),
    ["succeeded", "warnings", "failed", "cancelled"].map((state) =>
      element("li", state, say(state)),
    ),
  );

  $("jobs-card").hidden = journal.jobs.length === 0;
  fill(
    $("jobs"),
    journal.jobs.map((job) => {
      const line = element("li");
      const left = element("div");
      left.style.minWidth = "0";
      const name = element("div", "name", job.name);
      name.title = job.name;
      left.append(name);
      if (!job.active) left.append(element("div", "sub", say("off")));
      // A journal left behind by an agent that stopped mid-run must not claim a running backup.
      const running = job.running && data.status === "running";
      const state = running ? "running" : (job.last ?? "none");
      const text = running ? say("running") : job.last ? say(job.last) : say("never");
      const known = STATES.includes(state) || state === "running";
      line.append(left, element("span", `badge ${known ? state : "none"}`, text));
      return line;
    }),
  );

  $("empty").hidden = runs.length > 0;
  fill(
    $("runs"),
    runs.map((run) => {
      const line = element("li");
      const left = element("div");
      left.style.minWidth = "0";
      const name = element("div", "name", names.get(run.job) ?? `#${run.job}`);
      name.title = name.textContent ?? "";
      left.append(name);
      const details = [
        when(run.ended),
        say(run.kind),
        duration(run.ended - run.started),
        say("files", { n: run.files }),
      ];
      if (run.files_skipped > 0) details.push(say("skipped", { n: run.files_skipped }));
      left.append(element("div", "sub", details.join(", ")));
      const end = element("div", "end");
      end.append(element("span", `badge ${run.state}`, say(run.state)));
      end.append(element("div", "sub", bytes(run.bytes_uploaded)));
      line.append(left, end);
      return line;
    }),
  );
}

window.show = show;
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !event.defaultPrevented) window.ipc.postMessage("close");
});
window.addEventListener("DOMContentLoaded", () => window.ipc.postMessage("ready"));
