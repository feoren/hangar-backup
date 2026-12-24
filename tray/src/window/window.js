// Draws what the icon sends: `show` is called with the state and the journal of the agent.
"use strict";

const STATES = ["succeeded", "warnings", "failed", "cancelled"];
/** Runs in sight; the older ones unfold. */
const IN_SIGHT = 4;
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
    day: "numeric",
    month: "short",
    hour: "numeric",
    minute: "2-digit",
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

/** The jobs the button at the top starts, each with a message of its own. */
let startable = [];

/** A button that cannot be used keeps its place and the focus, and says so to screen readers. */
const allow = (button, allowed) => button.setAttribute("aria-disabled", String(!allowed));
const start = (jobs) => jobs.forEach((job) => window.ipc.postMessage(`start:${job}`));

/** What a job does now, or how its last backup ended. */
function stateOf(job, data) {
  // A journal left behind by an agent that stopped mid-run must not claim a running backup.
  const alive = data.status !== "idle";
  if (alive && data.status === "running" && job.running) return ["running", "running"];
  if (alive && job.waiting) return ["running", "waiting"];
  if (data.asked?.includes(job.id)) return ["running", "starting"];
  if (STATES.includes(job.last)) return [job.last, job.last];
  return ["none", "never"];
}

function jobLine(job, last, data, single) {
  const line = element("li", "line");
  const [state, key] = stateOf(job, data);
  const left = element("div", "text");
  const name = element("div", "name", job.name);
  name.title = job.name;
  const sub = element("div", "sub");
  sub.append(element("span", `badge ${state}`, say(key)));
  const more = [];
  if (last && state !== "running") more.push(ago(last.ended, data.now));
  if (!job.active) more.push(say("off"));
  if (more.length > 0) sub.append(`, ${more.join(", ")}`);
  left.append(name, sub);
  line.append(left);
  // With one job the button at the top does the same.
  if (single || !job.active || !canStart(data)) return line;
  const button = element("button", "play");
  button.type = "button";
  button.dataset.job = String(job.id);
  button.title = say("startOne", { name: job.name });
  button.setAttribute("aria-label", button.title);
  const free = state !== "running";
  allow(button, free);
  button.addEventListener("click", () => {
    if (free) start([job.id]);
  });
  line.append(button);
  return line;
}

/** Only an agent that runs and takes such wishes is offered one. */
const canStart = (data) =>
  data.status !== "idle" && data.journal?.can_start === true && !data.journal.pause;

/** The pause of the computer, which is not a job that is switched off. */
function showPause(data) {
  const alive = data.status !== "idle";
  const pause = alive ? (data.journal?.pause ?? null) : null;
  const can = alive && data.journal?.can_pause === true;
  // What failed stays in sight.
  document.body.toggleAttribute("data-paused", pause !== null && data.status !== "failed");
  $("paused").hidden = pause === null;
  $("resume").hidden = !can;
  $("pausing").hidden = !can || pause !== null;
  if (pause !== null) $("pausing").open = false;
  const until = pause?.until;
  $("paused-until").textContent =
    until == null ? say("pausedOpen") : say("pausedUntil", { time: when(until) });
}

function runLine(run, name) {
  const line = element("li", "line");
  const left = element("div", "text");
  const title = element("div", "name", name);
  title.title = name;
  const sub = element("div", "sub");
  sub.append(element("span", `badge ${run.state}`, say(run.state)), `, ${when(run.ended)}`);
  if (run.files_skipped > 0) sub.append(`, ${say("skipped", { n: run.files_skipped })}`);
  left.append(title, sub);
  const end = element("div", "end");
  const how = `${say(run.kind)}, ${duration(run.ended - run.started)}`;
  end.append(
    element("div", "", say("new", { size: bytes(run.bytes_uploaded) })),
    element("div", "", how),
    element("span", "spoken", say("files", { n: run.files })),
  );
  line.title = say("files", { n: run.files });
  line.append(left, end);
  return line;
}

function column(run, name, most) {
  const made = element("div", `column ${run.state}`);
  const label = `${name}, ${when(run.ended)}: ${bytes(run.bytes_uploaded)}, ${say(run.state)}`;
  made.setAttribute("role", "listitem");
  made.setAttribute("aria-label", label);
  made.title = label;
  const bar = element("span");
  bar.style.height = `${Math.max(3, (run.bytes_uploaded / most) * 100)}%`;
  made.append(bar);
  return made;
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
  $("state").textContent = data.statusText;
  if ($("spoken").textContent !== data.statusText) $("spoken").textContent = data.statusText;
  for (const [id, key] of [
    ["t-jobs", "jobs"],
    ["t-runs", "runs"],
    ["t-older", "older"],
    ["t-chart", "chart"],
    ["empty", "empty"],
    ["start", "start"],
    ["resume", "resume"],
    ["t-pause", "pause"],
    ["pause-hour", "pauseHour"],
    ["pause-morning", "pauseMorning"],
    ["pause-open", "pauseOpen"],
  ]) {
    $(id).textContent = say(key);
  }
  const journal = data.journal ?? { jobs: [], runs: [] };
  showPause(data);
  const names = new Map(journal.jobs.map((job) => [job.id, job.name]));
  const nameOf = (run) => names.get(run.job) ?? `#${run.job}`;
  const runs = [...journal.runs].reverse();
  $("last").textContent =
    runs.length === 0 ? say("never") : `${say("last")}: ${ago(runs[0].ended, data.now)}`;

  const active = journal.jobs.filter((job) => job.active);
  startable = active.filter((job) => stateOf(job, data)[0] !== "running").map((job) => job.id);
  $("start").hidden = active.length === 0 || !canStart(data);
  allow($("start"), startable.length > 0);

  // Whose wish came to nothing matters only where there is more than one.
  const [about, reason] = data.note ?? [];
  const whose = active.length > 1 && names.has(about) ? `${names.get(about)}: ` : "";
  const note = reason ? whose + say(reason) : "";
  if ($("note").textContent !== note) $("note").textContent = note;

  // The buttons are made anew; whoever uses the keyboard stays where they were.
  const focused = document.activeElement?.dataset?.job;
  $("jobs-card").hidden = journal.jobs.length === 0;
  fill(
    $("jobs"),
    journal.jobs.map((job) => {
      const last = runs.find((run) => run.job === job.id);
      return jobLine(job, last, data, active.length === 1);
    }),
  );
  if (focused) document.querySelector(`[data-job="${focused}"]`)?.focus();

  $("empty").hidden = runs.length > 0;
  $("runs-card").hidden = runs.length === 0;
  const charted = journal.runs.slice(-30);
  // A run that somebody cancelled is neither a success nor a failure, so it is not counted.
  const counted = charted.filter((run) => run.state !== "cancelled");
  const good = counted.filter((run) => run.state === "succeeded" || run.state === "warnings");
  const sum = charted.reduce((total, run) => total + run.bytes_uploaded, 0);
  const figures = [say("new", { size: bytes(sum) })];
  if (counted.length > 0) {
    figures.unshift(say("good", { good: good.length, all: counted.length }));
  }
  $("figures").textContent = figures.join(", ");
  const most = Math.max(1, ...charted.map((run) => run.bytes_uploaded));
  // A single column says nothing.
  $("chart").hidden = charted.length < 2;
  $("t-chart").hidden = charted.length < 2;
  $("chart").setAttribute("aria-label", say("chart"));
  fill(
    $("chart"),
    charted.map((run) => column(run, nameOf(run), most)),
  );
  const lines = runs.map((run) => runLine(run, nameOf(run)));
  fill($("runs"), lines.slice(0, IN_SIGHT));
  fill($("older-runs"), lines.slice(IN_SIGHT));
  $("older").hidden = lines.length <= IN_SIGHT;
}

window.show = show;
for (const button of document.querySelectorAll("[data-wish]")) {
  button.addEventListener("click", () => window.ipc.postMessage(button.dataset.wish));
}
$("start").addEventListener("click", () => start(startable));
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !event.defaultPrevented) window.ipc.postMessage("close");
});
window.addEventListener("DOMContentLoaded", () => window.ipc.postMessage("ready"));
