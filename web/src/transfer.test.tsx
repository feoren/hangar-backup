// A job on other computers: which folder is meant there, what is told, and what is sent.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { fetchJobs, type JobSettings, type Platform } from "./api";
import { App } from "./App";
import type { KnownFolder, FolderKind } from "./suggestions";
import { clear, click, problem, sent, serveInvented, settle, show, shown } from "./testing";
import { text } from "./text";
import {
  counterpart,
  excludesThere,
  pathsOf,
  settingsThere,
  type Row,
  type Side,
} from "./transfer";

const place = (kind: FolderKind, path: string, user: string): KnownFolder => ({
  kind,
  path,
  user,
  exclude: kind === "browser" ? [`${path}/**/Cache`] : [],
  covered: false,
  hidden: false,
});
const side = (platform: Platform, folders: KnownFolder[]): Side => ({
  platform,
  known: { seenMs: 0, folders, drives: [] },
});
const OFFICE = side("windows", [
  place("documents", "C:/Users/Alex/Documents", "Alex"),
  place("browser", "C:/Users/Alex/AppData/Browser", "Alex"),
]);
const LAPTOP = side("windows", [place("documents", "D:/Mia/Documents", "Mia")]);
const MAC = side("macos", [
  place("documents", "/Users/studio/Documents", "studio"),
  place("browser", "/Users/studio/Library/Browser", "studio"),
]);

describe("which folder is meant", () => {
  it("is the one of the same kind, also on another system", () => {
    expect(counterpart("C:/Users/Alex/Documents", OFFICE, MAC)).toBe("/Users/studio/Documents");
    expect(counterpart("C:/Users/Alex/Documents/Tax", OFFICE, LAPTOP)).toBe("D:/Mia/Documents/Tax");
  });

  it("is the same place for what belongs to nobody, on the same system only", () => {
    expect(counterpart("D:/Photos", OFFICE, LAPTOP)).toBe("D:/Photos");
    expect(counterpart("D:/Photos", OFFICE, MAC)).toBeNull();
  });

  it("is not guessed between several people, only the one of the same name", () => {
    const two = side("windows", [
      place("documents", "C:/Users/Mia/Documents", "Mia"),
      place("documents", "C:/Users/alex/Documents", "alex"),
    ]);
    expect(counterpart("C:/Users/Alex/Documents", OFFICE, two)).toBe("C:/Users/alex/Documents");
    const others = side("windows", [
      place("documents", "C:/Users/Mia/Documents", "Mia"),
      place("documents", "C:/Users/Tom/Documents", "Tom"),
    ]);
    expect(counterpart("C:/Users/Alex/Documents", OFFICE, others)).toBeNull();
  });

  it("never takes one browser for another", () => {
    expect(counterpart("C:/Users/Alex/AppData/Browser", OFFICE, MAC)).toBeNull();
  });
});

const row = (from: string, to: string | null, there = true): Row => ({ from, to, there });

it("leaves out what is not there, and what lies in another folder", () => {
  const rows = [
    row("a", "C:/Data/Inside"),
    row("b", "C:/Data"),
    row("c", "c:/data"),
    row("d", "C:/Gone", false),
    row("e", null, false),
  ];
  expect(pathsOf(rows, "windows")).toEqual(["C:/Data"]);
});

it("lets the exceptions follow their folder and names the ones that say nothing there", () => {
  const rows = [
    row("C:/Users/Alex/Documents", "/Users/studio/Documents"),
    row("D:/Photos", null, false),
  ];
  const all = ["*.tmp", "C:\\Users\\Alex\\Documents\\old", "D:/Photos/raw", "C:/Windows/**"];
  expect(excludesThere(all, rows, "windows", MAC)).toEqual({
    excludes: ["*.tmp", "/Users/studio/Documents/old"],
    lost: ["C:/Windows/**"],
  });
});

it("takes neither scripts nor the drive along", () => {
  const job: JobSettings = {
    name: "Documents",
    enabled: false,
    method: "incremental",
    schedules: [{ kind: "full", weekdays: [0], minute: 60 }],
    retention: { keepLast: 5, keepDays: null },
    paths: ["C:/Data"],
    excludes: [],
    hooks: { before: "stop.ps1", after: null },
    onConnect: { volume: "7a1b", everyHours: 12 },
  };
  const made = settingsThere(job, [row("C:/Data", "C:/Data")], "windows", LAPTOP);
  expect(made).toEqual({
    name: "Documents",
    enabled: true,
    method: "incremental",
    schedules: job.schedules,
    retention: job.retention,
    paths: ["C:/Data"],
    excludes: [],
  });
});

describe("the page", () => {
  beforeEach(() => {
    history.replaceState(null, "", "/jobs/1/transfer");
    localStorage.clear();
  });
  afterEach(clear);

  const JOB = {
    name: "Documents",
    enabled: true,
    method: "incremental",
    schedules: [{ kind: "incremental", weekdays: [0, 2], minute: 720 }],
    retention: { keep_last: 10, keep_days: 90 },
    paths: ["C:/Users/Alex/Documents", "D:/Music"],
    excludes: ["*.tmp"],
    hooks: { before: "stop.ps1" },
  };
  /** The invented server with the job above in place of the first one. */
  async function open(first: Parameters<typeof serveInvented>[1] = () => undefined, options = {}) {
    serveInvented(options, first);
    await fetch("/api/v1/jobs/1", { method: "PUT", body: JSON.stringify(JOB) });
    sent.length = 0;
    await show(<App />);
  }
  const box = (name: string) => {
    const label = [...document.querySelectorAll(".transfer-targets label")].find((one) =>
      one.textContent.startsWith(name),
    );
    const input = label?.querySelector("input");
    if (!input) throw new Error(`no computer ${name}`);
    return input;
  };
  const choose = async (name: string) => {
    act(() => {
      box(name).click();
    });
    await settle();
    await settle();
  };
  const submit = () => document.querySelector<HTMLButtonElement>(".form-end button:not(.quiet)");

  it("is reached from the menu of the job", async () => {
    history.replaceState(null, "", "/jobs/1");
    await open();
    await click(text("transfer"));
    expect(location.pathname).toBe("/jobs/1/transfer");
  });

  it("shows what is there, names what is not, and makes the job with the rest", async () => {
    await open();
    expect(shown()).toContain(text("transfer.not_taken"));
    expect(submit()?.disabled).toBe(true);
    expect(shown()).toContain(text("transfer.missing.computer"));
    await choose("MacBook Air");
    expect(shown()).toContain("/Users/studio/Documents");
    expect(shown()).toContain(text("transfer.there"));
    expect(shown()).toContain(text("transfer.unclear"));
    // Looking changes nothing.
    expect(sent.filter(({ path }) => path.endsWith("/jobs"))).toEqual([]);
    await click(text("transfer.submit", { count: 1 }));
    const made = sent.filter(({ path }) => path.endsWith("/jobs"));
    expect(made.map(({ path }) => path)).toEqual(["/devices/3/jobs"]);
    expect(made[0]?.body).toMatchObject({
      paths: ["/Users/studio/Documents"],
      excludes: ["*.tmp"],
    });
    expect(JSON.stringify(made[0]?.body)).not.toContain("stop.ps1");
    expect(shown()).toContain(text("transfer.made"));
    expect(shown()).toContain(text("transfer.back"));
  });

  it("names a folder that is not there, and makes nothing without one", async () => {
    await open(({ path }) =>
      path === "/devices/3/browse" ? problem(409, "not_listed") : undefined,
    );
    await choose("MacBook Air");
    expect(shown()).toContain("/Users/studio/Documents");
    expect(shown()).toContain(text("transfer.gone"));
    expect(shown()).toContain(text("transfer.missing.folder"));
    expect(submit()?.disabled).toBe(true);
  });

  it("cannot choose a computer that is off", async () => {
    await open();
    expect(box("Family laptop").disabled).toBe(true);
    expect(shown()).toContain(text("transfer.offline"));
  });

  it("claims nothing about a computer that does not answer, and asks it again", async () => {
    let silent = true;
    await open(({ path }) =>
      silent && path === "/devices/3/browse" ? problem(504, "silent") : undefined,
    );
    await choose("MacBook Air");
    expect(shown()).toContain(text("transfer.silent", { device: "MacBook Air" }));
    expect(shown()).not.toContain(text("transfer.gone"));
    silent = false;
    await click(text("retry"));
    await settle();
    expect(shown()).toContain(text("transfer.there"));
  });

  it("tells the reason when it could not be made, and lets try again", async () => {
    let broken = true;
    await open(({ path, method }) =>
      broken && method === "POST" && path === "/devices/3/jobs" ? problem(500, "other") : undefined,
    );
    await choose("MacBook Air");
    await click(text("transfer.submit", { count: 1 }));
    expect(document.querySelector(".transfer-plan [role=alert]")?.textContent).not.toBe("");
    expect(shown()).not.toContain(text("transfer.made"));
    broken = false;
    await click(text("transfer.submit", { count: 1 }));
    expect(shown()).toContain(text("transfer.made"));
  });

  it("says when a job of the same name is there already", async () => {
    JOB.name = "Projects";
    await open();
    JOB.name = "Documents";
    await choose("MacBook Air");
    expect(shown()).toContain(text("transfer.namesake", { name: "Projects" }));
  });

  it("is not for the image of a disk", async () => {
    await open(undefined, { disks: true });
    const jobs = await fetchJobs();
    const image = jobs.ok ? jobs.value.find((one) => one.image) : undefined;
    if (!image) throw new Error("no job for a disk");
    clear();
    history.replaceState(null, "", `/jobs/${String(image.id)}`);
    await show(<App />);
    expect(shown()).not.toContain(text("transfer"));
    clear();
    history.replaceState(null, "", `/jobs/${String(image.id)}/transfer`);
    await show(<App />);
    expect(shown()).toContain(text("transfer.image"));
  });
});
