// Renders the README screenshots into docs/images: the built web interface (web/dist) and the
// status window of the icon beside the clock, with invented data, in a headless Chromium based
// browser. One image per scene and color scheme, e.g. hangar-backup-dark.png (the overview) and
// hangar-backup-history-light.png. Modeled on the readme-shots tools of Hangar and Hangar Drive
// (MIT, same owner).
//
// Usage, in web/: pnpm readme:shots [--scene <name>]... [--out <dir>]   (default: every scene)
//
// The interface is the one that was built last, so run `pnpm build` after a change of it. The clock
// stands still (data.mjs), so the same interface gives the same images. Never touches a running
// Hangar Backup: it starts a server of its own on a free port of 127.0.0.1. Temporary files (the
// browser's profile) are under tests/.tmp/readme-shots, which it removes at the end; a scene that
// gets stuck leaves the page as it stood in tests/.tmp/readme-shots-failed-<scene>.png.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

import { findBrowser, launchBrowser, sleep, waitFor } from "./browser.mjs";
import { makeData, NOW, OPENED_FOLDER, trayState } from "../../web/demo/data.mjs";
import { optimizePng, pngSize } from "./png.mjs";
import { startServer } from "./server.mjs";

const REPO = path.resolve(import.meta.dirname, "../..");
const WORK = path.join(REPO, "tests/.tmp/readme-shots");
const OUT_DIR = path.join(REPO, "docs/images");

/** The window in CSS pixels; more device pixels than that keep the text sharp on any screen. */
const WIDTH = 1296;
const HEIGHT = 839;
const SCALE = 1.5;
const KB = 1024;
const MAX_BYTES = 300 * KB;
const SCHEMES = ["dark", "light"];

const DATA = makeData();
/** The newest backup of a whole disk. */
const DISK_BACKUP = makeData({ disks: true }).runs.find((run) => run.image && run.restorable).id;

/** A folder of photos in the newest backup of them. */
const PHOTOS = `/backups/${DATA.runs.find((run) => run.job_id === 2 && run.restorable).id}?${new URLSearchParams({ path: "D:/Photos/Lake weekend" })}`;

/** Where the notes are that somebody goes on with every day. */
const NOTES = "D:/Office/Meeting notes";

/** Where the server of the pictures is, for a page that shows its own address. */
const PUBLIC_ADDRESS = "https://backup.example.org";

/** The same browser on every machine: "Add computer" offers its system first. */
const USER_AGENT =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/** The first element matching `selector` whose text starts with `label`, as an expression. */
const find = (selector, label = "") =>
  `[...document.querySelectorAll(${JSON.stringify(selector)})]` +
  `.find((element) => element.textContent.trim().startsWith(${JSON.stringify(label)}))`;

const shows = (selector, label) => `Boolean(${find(selector, label)})`;

/** Calls the element's own click(): no pointer moves, not even in the headless browser. */
const click = (selector, label) => `(() => {
  const target = ${find(selector, label)};
  if (!target) throw new Error(${JSON.stringify(`Nothing to click: ${selector} ${label ?? ""}`)});
  target.click();
})()`;

/** Chooses the row of the folder picker or the file list named `name`. */
const tick = (row, name) => `(() => {
  const target = ${find(row, name)}?.querySelector("input[type=checkbox]");
  if (!target) throw new Error(${JSON.stringify(`Nothing to choose: ${name}`)});
  target.click();
})()`;

/** Types into the field of the open dialog, as the page itself hears it. */
const typeInDialog = (value) => `(() => {
  const field = document.querySelector("dialog input");
  const { set } = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  set.call(field, ${JSON.stringify(value)});
  field.dispatchEvent(new Event("input", { bubbles: true }));
})()`;

/** A clock that goes ten times as fast, for a backup that is on its way. */
const quick = () => NOW + Math.floor(performance.now() / 100);

const button = (label) => shows("main button, main a.button", label);
const press = (label) => click("main button, main a.button", label);
const KEY_LATER = { run: press("Do this later"), ready: button("Add computer") };
const FIRST_JOB = [
  KEY_LATER,
  { run: press("Add computer"), ready: shows("dialog .added") },
  {
    run: click("dialog .actions button:last-child"),
    ready: `!document.querySelector("dialog") && ${shows(".measured strong", "About")}`,
  },
];

/** Those of the first steps that are in the README. */
const SHOWN_STEPS = ["cover", "live"];

/** From a new server to the first backup, and what helps on the way; each also on a phone. */
const FIRST_STEPS = [
  { name: "welcome", address: "/", state: { fresh: true }, ready: button("Start setting up") },
  { name: "start-key", address: "/start", state: { fresh: true }, ready: button("Do this later") },
  {
    name: "start-computer",
    address: "/start",
    state: { fresh: true },
    ready: button("Do this later"),
    steps: [KEY_LATER],
  },
  {
    name: "start-job",
    address: "/start",
    state: { fresh: true },
    ready: button("Do this later"),
    steps: FIRST_JOB,
    height: 1000,
  },
  {
    name: "start-backup",
    address: "/start",
    state: { fresh: true, clock: quick, runSeconds: 7_200 },
    ready: button("Do this later"),
    steps: [
      ...FIRST_JOB,
      { run: press("Save and back up"), ready: shows(".live span:last-child", "about") },
    ],
  },
  {
    name: "start-done",
    address: "/start",
    state: { fresh: true, clock: quick, runSeconds: 5 },
    ready: button("Do this later"),
    steps: [...FIRST_JOB, { run: press("Save and back up"), ready: button("Open backup") }],
  },
  {
    name: "leave-out",
    address: "/devices/1/new-job",
    top: ".leave-out",
    ready: shows(".measured strong", "About"),
    height: 1100,
    steps: [
      { run: `document.querySelector("details.advanced > summary").click()` },
      {
        run: `document.querySelector(".leave-out li:nth-child(3) summary").click()`,
        ready: shows(".leave-out .saves", "Saves"),
      },
    ],
  },
  {
    name: "measured",
    address: "/devices/1/new-job",
    ready: shows(".measured strong", "About"),
    height: 1000,
  },
  {
    name: "cover",
    address: `/devices/1/cover?${new URLSearchParams({ path: "D:/Office/Contracts" })}`,
    ready: button("Keep these backups"),
  },
  {
    name: "cover-missing",
    address: `/devices/1/cover?${new URLSearchParams({ path: "D:/Office" })}`,
    ready: button("Back up this folder"),
  },
  {
    name: "cover-unsure",
    address: `/devices/1/cover?${new URLSearchParams({ path: "D:" })}`,
    ready: shows(".cover h2", "This cannot"),
  },
  {
    name: "cover-start",
    address: "/devices/1/cover",
    ready: button("Choose folder"),
  },
  {
    name: "at-none",
    address: `/devices/1/at?${new URLSearchParams({ path: "D:/Elsewhere" })}`,
    ready: button("To the computer"),
  },
  {
    name: "cover-card",
    address: "/devices/1/search",
    ready: button("Choose folder"),
    height: 1700,
  },
  {
    name: "live-run",
    address: "/runs",
    state: { live: true, clock: quick, runSeconds: 7_200 },
    ready: `Boolean(document.querySelector("main a[href^='/runs/']"))`,
    steps: [
      {
        run: `document.querySelector("main a[href^='/runs/']").click()`,
        ready: shows(".live span:last-child", "about"),
      },
    ],
    height: 900,
  },
  {
    name: "live",
    address: "/",
    state: { live: true, clock: quick, runSeconds: 7_200 },
    ready: shows(".live span:last-child", "about"),
    height: 900,
  },
].flatMap((scene) => {
  const file = `hangar-backup-${scene.name}`;
  const phone = { name: `${scene.name}-phone`, file: `${file}-phone`, width: 360, height: 1200 };
  return [
    { ...scene, file, extra: !SHOWN_STEPS.includes(scene.name) },
    { ...scene, ...phone, extra: true },
  ];
});

/**
 * The scenes, in README order. `file`: the image name without scheme; `address`: the page;
 * `ready`: what must be true once it is there; `steps`: what to run then, each with what must be
 * true before the next; `top`: the element the page is scrolled to; `width` and `height`: the
 * window, if not the usual one; `state`: what the invented server starts with; `named`: whether the
 * page is opened at PUBLIC_ADDRESS, as it shows where it is; `extra`: not in the README now, so it
 * is taken only when `--scene` names it.
 */
const SCENES = [
  {
    // The hero: what needs a look, then the computers with their last 30 days.
    name: "overview",
    file: "hangar-backup",
    address: "/",
    ready: `document.querySelectorAll(".job .strip").length === 5`,
    height: 752,
  },
  {
    // A folder of a backup with a few things chosen, ready to go back.
    name: "restore",
    extra: true,
    file: "hangar-backup-restore",
    address: `/backups/${DATA.opened}?${new URLSearchParams({ path: OPENED_FOLDER })}`,
    ready: shows(".entries li", "Contracts"),
    height: 848,
    steps: [
      { run: tick(".entries li", "Contracts") },
      { run: tick(".entries li", "Budget 2027") },
      {
        run: tick(".entries li", "Project plan"),
        ready: shows(".chosen-bar button", "Restore"),
      },
    ],
  },
  {
    // A new job: what was found on the computer, and two folders chosen there.
    name: "job",
    file: "hangar-backup-job",
    height: 900,
    address: "/devices/1/new-job",
    ready: shows(".job-form button", "Choose"),
    steps: [
      {
        run: click(".job-form button", "Choose"),
        ready: shows(".listing .entry", "D:"),
      },
      {
        run: click(".listing .entry", "D:"),
        ready: shows(".listing .entry", "Videos"),
      },
      { run: tick(".listing li", "Music") },
      {
        run: tick(".listing li", "Videos"),
        ready: shows("dialog .paths li", "D:\\Videos"),
      },
      {
        run: click("dialog .actions button:last-child"),
        ready: `!document.querySelector("dialog")`,
      },
    ],
  },
  {
    // An invite made: one line for the terminal on Linux, with the installer for Windows beside it.
    name: "add-computer",
    extra: true,
    file: "hangar-backup-add-computer",
    address: "/",
    ready: shows(".page-title button", "Add computer"),
    steps: [
      {
        run: click(".page-title button", "Add computer"),
        ready: shows("dialog .segments button"),
      },
      {
        run: click("dialog .segments button", "Linux"),
        ready: shows("dialog pre", "cd "),
      },
    ],
  },
  {
    // Every backup by day, with its result, and a restore above them.
    name: "history",
    extra: true,
    file: "hangar-backup-history",
    address: "/runs",
    ready: `${shows(".restores li")} && ${shows(".day h3", "Yesterday")}`,
    height: 804,
  },
  {
    // The page of the figures and charts of the last 30 days.
    name: "statistics",
    extra: true,
    file: "hangar-backup-statistics",
    address: "/statistics",
    ready: `document.querySelectorAll(".charts .chart").length === 5`,
    height: 884,
  },
  {
    // What is different in a backup from the one before.
    name: "changes",
    extra: true,
    file: "hangar-backup-changes",
    address: `/backups/${DATA.opened}/changes`,
    ready: shows(".entries li"),
    height: 712,
  },
  {
    // The users with the computers each of them sees.
    name: "users",
    extra: true,
    file: "hangar-backup-users",
    address: "/settings/people",
    ready: `document.querySelectorAll(".members > li").length === 3`,
    state: { members: true },
    height: 684,
  },
  {
    // The backup of a whole disk: its partitions and the ways to get all of it back.
    name: "disk",
    extra: true,
    file: "hangar-backup-disk",
    address: `/backups/${DISK_BACKUP}`,
    ready: shows(".entries li", "Partition 2"),
    state: { disks: true },
    height: 910,
  },
  {
    // What to do when a computer no longer starts, up to the code for the rescue stick.
    name: "rescue",
    file: "hangar-backup-rescue",
    address: "/devices/1/rescue",
    ready: shows(".rescue-typed"),
    state: { disks: true },
    named: true,
    height: 1296,
    steps: [
      {
        run: click(".step button", "Create code"),
        ready: `Boolean(document.querySelector("dialog input"))`,
      },
      { run: typeInDialog("an invented password") },
      { run: click("dialog button[type=submit]"), ready: shows(".rescue-code") },
    ],
  },
  {
    // One search through the backups of every computer.
    name: "find",
    file: "hangar-backup-find",
    address: "/search?q=re",
    ready:
      `document.querySelectorAll(".found-there").length > 1` +
      ` && !document.querySelector("main progress")`,
  },
  {
    // A folder of photos as tiles, one of them chosen.
    name: "photos",
    extra: true,
    file: "hangar-backup-photos",
    address: PHOTOS,
    top: ".folder-tools",
    ready: shows(".folder-tools .segments button", "Tiles"),
    steps: [
      {
        run: click(".folder-tools .segments button", "Tiles"),
        ready: `document.querySelectorAll("canvas[data-there]").length >= 2`,
      },
      {
        run: tick(".file-tile", "Harbor"),
        ready: shows(".chosen-bar button", "Restore"),
      },
    ],
  },
  {
    // The link to one file, just made, with its code for a phone.
    name: "share",
    file: "hangar-backup-share",
    address: PHOTOS,
    named: true,
    ready: shows(".folder-tools .segments button", "Tiles"),
    steps: [
      { run: click("button.download"), ready: `Boolean(document.querySelector("dialog form"))` },
      { run: `document.querySelector("dialog input[type=checkbox]").click()` },
      {
        run: `document.querySelector("dialog form").requestSubmit()`,
        ready: `Boolean(document.querySelector("dialog .qr"))`,
      },
    ],
  },
  {
    // What to print and put into a drawer.
    name: "emergency",
    extra: true,
    file: "hangar-backup-emergency",
    address: "/emergency",
    state: { disks: true },
    named: true,
    height: 1180,
    ready: `Boolean(document.querySelector(".sheet"))`,
  },
  {
    // What was kept of one file, from the newest version on.
    name: "versions",
    extra: true,
    file: "hangar-backup-versions",
    address: `/devices/1/versions?${new URLSearchParams({ path: `${OPENED_FOLDER}/Budget 2027.xlsx` })}`,
    ready: shows(".versions li"),
    height: 700,
  },
  {
    // The recovery key, the check, the test restores and the second copy.
    name: "settings",
    extra: true,
    file: "hangar-backup-settings",
    address: "/settings/safe",
    ready: shows(".settings .ok-line"),
    height: 900,
  },
  {
    // The computers by their groups, each with its sign and color.
    name: "groups",
    extra: true,
    file: "hangar-backup-groups",
    address: "/",
    ready: `document.querySelectorAll(".group-head").length === 2`,
    state: { groups: true },
    height: 960,
  },
  {
    // The same, compact.
    name: "compact",
    extra: true,
    file: "hangar-backup-compact",
    address: "/",
    ready: shows(".page-title button", "View"),
    state: { groups: true },
    steps: [
      { run: click(".page-title button", "View"), ready: shows("dialog .segments button") },
      { run: click("dialog .segments button", "Compact"), ready: shows(".brief-jobs li") },
      {
        run: click("dialog .actions button:last-child"),
        ready: `!document.querySelector("dialog")`,
      },
    ],
  },
  {
    // How the overview looks here.
    name: "view",
    extra: true,
    file: "hangar-backup-view",
    address: "/",
    ready: shows(".page-title button", "View"),
    steps: [{ run: click(".page-title button", "View"), ready: shows("dialog .arrange li") }],
  },
  {
    // The order of the computers.
    name: "arrange",
    extra: true,
    file: "hangar-backup-arrange",
    address: "/",
    ready: shows(".page-title button", "View"),
    state: { groups: true },
    steps: [
      { run: click(".page-title button", "View"), ready: shows("dialog .view-arrange button") },
      { run: click("dialog .view-arrange button"), ready: shows("dialog .arrange-group") },
    ],
  },
  {
    // The group, the sign and the color of a computer.
    name: "look",
    extra: true,
    file: "hangar-backup-look",
    address: "/devices/1/settings",
    ready: shows(".about button", "Group"),
    state: { groups: true },
    steps: [{ run: click(".about button", "Group"), ready: shows("dialog .chip") }],
  },
  {
    // What takes the most space, as a map.
    name: "map",
    file: "hangar-backup-map",
    address: `/jobs/1/large?${new URLSearchParams({ path: "D:/Office" })}`,
    ready: shows(".folder-tools .segments button", "Map"),
    steps: [{ run: click(".folder-tools .segments button", "Map"), ready: shows(".large-map li") }],
  },
  {
    // Two versions of a text beside each other.
    name: "compare",
    file: "hangar-backup-compare",
    address: `/devices/1/versions?${new URLSearchParams({ path: `${NOTES}/Weekly.md` })}`,
    ready: `${shows(".versions li")} && ${shows(".preview-text pre")}`,
    steps: [
      {
        run: `document.querySelector(".versions li button[title=Compare]").click()`,
        ready: shows(".diff-row"),
      },
    ],
  },
  {
    // The timeline of a file, with what was in it.
    name: "file-timeline",
    extra: true,
    file: "hangar-backup-file-timeline",
    address: `/devices/1/versions?${new URLSearchParams({ path: `${NOTES}/Weekly.md` })}`,
    ready: `${shows(".versions li")} && ${shows(".preview-text pre")}`,
  },
  {
    // A picture before and after.
    name: "compare-picture",
    extra: true,
    file: "hangar-backup-compare-picture",
    address: `/devices/1/versions?${new URLSearchParams({ path: "D:/Photos/Lake weekend/Harbor.jpg" })}`,
    // A photo is large: a little less of the page keeps it below MAX_BYTES.
    height: 800,
    ready: shows(".versions li"),
    steps: [
      {
        run: `document.querySelector(".versions li button[title=Compare]").click()`,
        ready: `Boolean(document.querySelector(".split[data-ready]"))`,
      },
    ],
  },
  {
    // The window of the icon beside the clock, as wide as the icon opens it.
    name: "tray",
    file: "hangar-backup-tray",
    address: "/tray/index.html",
    ready: `typeof window.show === "function"`,
    steps: [{ run: showTray(), ready: shows("#runs li") }],
    width: 380,
    height: 664,
    scale: 2,
  },
  ...FIRST_STEPS,
];

/** What the icon does every two seconds. */
function showTray() {
  const texts = JSON.parse(readFileSync(path.join(REPO, "tray/src/window/texts.json"), "utf8"));
  return `window.show(${JSON.stringify(trayState(DATA, texts))})`;
}

/** Runs before the page's own scripts: the clock stands still, and the colors are chosen. */
const prelude = (scheme) => `(() => {
  const now = ${NOW * 1000};
  globalThis.Date = class extends Date {
    constructor(...parts) {
      if (parts.length === 0) super(now);
      else super(...parts);
    }
    static now() {
      return now;
    }
  };
  // The status window tells the icon that it is ready.
  globalThis.ipc = { postMessage: () => undefined };
  // Nothing left from the scene before, such as the draft of a job.
  sessionStorage.clear();
  localStorage.setItem("hangar-backup-theme", ${JSON.stringify(scheme)});
})()`;

/** Ends every animation, stops endless ones on a fixed frame and takes the focus ring away. */
const CALM = `(() => {
  document.activeElement?.blur();
  for (const animation of document.getAnimations()) {
    if (animation.effect?.getComputedTiming().iterations !== Infinity) {
      animation.finish();
      continue;
    }
    animation.pause();
    animation.currentTime = 0;
  }
})()`;

/** What does not fit: the page must not scroll sideways, whatever the text. */
const TOO_WIDE = `document.documentElement.scrollWidth > document.documentElement.clientWidth`;

/** Answers for PUBLIC_ADDRESS from the server at `url`, so nothing leaves the computer. */
async function answerAs(page, url) {
  page.on("Fetch.requestPaused", ({ requestId, request }) => {
    const answer = async () => {
      const { pathname, search } = new URL(request.url);
      const response = await fetch(`${url()}${pathname}${search}`, {
        method: request.method,
        headers: request.headers,
        ...(request.postData && { body: request.postData }),
      });
      const body = Buffer.from(await response.arrayBuffer()).toString("base64");
      const responseHeaders = [...response.headers]
        .filter(([header]) => !["content-length", "transfer-encoding"].includes(header))
        .map(([header, value]) => ({ name: header, value }));
      const responseCode = response.status;
      await page.send("Fetch.fulfillRequest", { requestId, responseCode, responseHeaders, body });
    };
    answer().catch(() =>
      page.send("Fetch.failRequest", { requestId, errorReason: "Failed" }).catch(() => undefined),
    );
  });
  await page.send("Fetch.enable", { patterns: [{ urlPattern: `${PUBLIC_ADDRESS}/*` }] });
}

async function render(page, url, scene, scheme) {
  await page.send("Emulation.setDeviceMetricsOverride", {
    width: scene.width ?? WIDTH,
    height: scene.height ?? HEIGHT,
    deviceScaleFactor: scene.scale ?? SCALE,
    mobile: false,
  });
  await page.send("Emulation.setUserAgentOverride", {
    userAgent: USER_AGENT,
    acceptLanguage: "en-US",
  });
  await page.send("Emulation.setTimezoneOverride", { timezoneId: "UTC" });
  await page.send("Emulation.setLocaleOverride", { locale: "en-US" });
  await page.send("Emulation.setEmulatedMedia", {
    features: [{ name: "prefers-color-scheme", value: scheme }],
  });
  const { identifier } = await page.send("Page.addScriptToEvaluateOnNewDocument", {
    source: prelude(scheme),
  });
  try {
    await page.goto(`${scene.named ? PUBLIC_ADDRESS : url}${scene.address}`);
    const steps = [{ ready: scene.ready }, ...(scene.steps ?? [])];
    for (const [index, { run, ready }] of steps.entries()) {
      if (run) await page.evaluate(run);
      await waitFor(() => page.evaluate(ready ?? "true"), {
        what: `step ${index} of the scene ${scene.name}`,
      });
    }
    await page.evaluate(`document.fonts.ready.then(() => true)`);
    if (scene.top) {
      await page.evaluate(
        `document.querySelector(${JSON.stringify(scene.top)}).scrollIntoView({ block: "start", behavior: "instant" })`,
      );
    }
    await sleep(400);
    await page.evaluate(CALM);
    await sleep(200);
    if (await page.evaluate(TOO_WIDE)) throw new Error(`${scene.name}: wider than the window.`);
    return await page.screenshot();
  } finally {
    await page.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
  }
}

/** The scenes from `--scene a --scene b` or `--scene a,b` and the folder from `--out`. */
function readArguments(argv) {
  const names = [];
  let out = OUT_DIR;
  for (let index = 0; index < argv.length; index += 2) {
    const [option, value] = [argv[index], argv[index + 1]];
    if (option === "--scene" && value) names.push(...value.split(","));
    else if (option === "--out" && value) out = path.resolve(value);
    else throw new Error("Usage: pnpm readme:shots [--scene <name>]... [--out <dir>]");
  }
  const unknown = names.filter((name) => !SCENES.some((scene) => scene.name === name));
  if (unknown.length > 0) {
    const known = SCENES.map((scene) => scene.name).join(", ");
    throw new Error(`Unknown scene ${unknown.join(", ")}. Known: ${known}.`);
  }
  const scenes = SCENES.filter(({ name, extra }) =>
    names.length === 0 ? !extra : names.includes(name),
  );
  return { scenes, out };
}

/** Checks the size of a finished image and writes it. */
function save(raw, scene, scheme, out) {
  const image = optimizePng(raw);
  const { width, height } = pngSize(image);
  const name = `${scene.file}-${scheme}.png`;
  const scale = scene.scale ?? SCALE;
  const wanted = [scene.width ?? WIDTH, scene.height ?? HEIGHT].map((side) => side * scale);
  if (Math.abs(width - wanted[0]) > 1 || Math.abs(height - wanted[1]) > 1) {
    throw new Error(`${name}: got ${width} x ${height}, expected ${wanted.join(" x ")}.`);
  }
  if (image.length > MAX_BYTES) {
    throw new Error(`${name}: ${Math.round(image.length / KB)} KB, more than 300 KB.`);
  }
  writeFileSync(path.join(out, name), image);
  console.log(`${name}: ${width} x ${height}, ${Math.round(image.length / KB)} KB`);
}

const removeWork = () =>
  rmSync(WORK, {
    recursive: true,
    force: true,
    maxRetries: 10,
    retryDelay: 300,
  });

async function main() {
  const { scenes, out } = readArguments(process.argv.slice(2));
  const manifest = JSON.parse(readFileSync(path.join(REPO, "web/package.json"), "utf8"));
  // A release writes X.Y.Z+Build there; shown is X.Y.Z-Build, as the real server says it.
  const version = manifest.version.replace("+", "-");
  const browser = findBrowser();
  let server = null;
  let page = null;
  const problems = [];
  try {
    removeWork();
    mkdirSync(WORK, { recursive: true });
    mkdirSync(out, { recursive: true });
    page = await launchBrowser(browser, path.join(WORK, "profile"));
    await answerAs(page, () => server.url);
    for (const scene of scenes) {
      for (const scheme of SCHEMES) {
        // A new one each time: a scene may change what the server has.
        server = await startServer(REPO, version, scene.state);
        try {
          save(await render(page, server.url, scene, scheme), scene, scheme, out);
        } catch (error) {
          const failed = path.join(REPO, `tests/.tmp/readme-shots-failed-${scene.name}.png`);
          await page.screenshot().then(
            (shot) => writeFileSync(failed, shot),
            () => undefined,
          );
          throw error;
        }
        problems.push(...server.unknown.map((request) => `no answer for ${request}`));
        await server.close();
        server = null;
      }
    }
    problems.push(...page.logs.filter((line) => /^(error|exception)/i.test(line)));
    if (problems.length > 0) throw new Error(`The pages reported:\n  ${problems.join("\n  ")}`);
  } finally {
    await page?.close().catch(() => undefined);
    await server?.close();
    removeWork();
  }
}

main().catch((error) => {
  console.error(`readme-shots: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
});
