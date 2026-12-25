// A running backup: how far it is, how fast it goes and when the rest is a promise nobody can keep.

import { afterEach, describe, expect, it, vi } from "vitest";

import type { Run } from "./api";
import { roughly, roughTime, share } from "./format";
import { leftText, paceOf, partOf, tabOf, withSample, type Sample } from "./live";
import { Overview } from "./Overview";
import { RunPage } from "./Runs";
import { clear, serveInvented, settle, show, shown } from "./testing";
import { text } from "./text";

afterEach(() => {
  vi.useRealTimers();
  clear();
});

const STATS = {
  files: 0,
  folders: 0,
  bytes: 0,
  filesRead: 0,
  bytesRead: 0,
  bytesUploaded: 0,
  filesSkipped: 0,
};
type Running = Pick<Run, "stats" | "image" | "expected" | "held">;
const at = (seconds: number, bytes: number, more: Partial<Running> = {}): Running => ({
  stats: { ...STATS, bytes },
  expected: { files: 10, bytes: 1000, heardMs: seconds * 1000 },
  ...more,
});
const follow = (runs: Running[]) => runs.reduce<Sample[]>(withSample, []);

describe("how far a backup is", () => {
  it("is known only when the server says what to expect", () => {
    expect(partOf({ stats: { ...STATS, bytes: 500 } })).toBeNull();
    expect(partOf(at(0, 500))).toBe(0.5);
    expect(partOf(at(0, 0, { expected: { files: 0, bytes: 0, heardMs: 0 } }))).toBeNull();
  });

  it("never says all of it while it runs", () => {
    expect(partOf(at(0, 1000))).toBe(0.99);
    expect(partOf(at(0, 5000))).toBe(0.99);
  });

  it("counts files when there are only empty ones, and an image by what is read", () => {
    const empty = { files: 10, bytes: 0, heardMs: 0 };
    expect(partOf({ stats: { ...STATS, files: 4 }, expected: empty })).toBe(0.4);
    expect(partOf(at(0, 900, { stats: { ...STATS, bytesRead: 250 }, image: true }))).toBe(0.25);
  });

  it("goes into the tab, for all that run together", () => {
    expect(tabOf([])).toBeNull();
    expect(tabOf([at(0, 420)])).toBe(share(0.42));
    expect(tabOf([at(0, 200), at(0, 600)])).toBe(share(0.4));
    expect(tabOf([at(0, 200), { stats: STATS }])).toBeNull();
  });
});

describe("how long it still takes", () => {
  const even = [0, 10, 20, 30].map((time) => at(time, time * 10));

  it("needs a few answers over a while", () => {
    const last = at(30, 300);
    expect(paceOf(follow(even.slice(0, 3)), at(20, 200), 20_000)).toBeNull();
    const pace = paceOf(follow(even), last, 30_000);
    expect(pace).toEqual({ speed: 10, left: 70 });
    expect(leftText({ speed: 10, left: null })).toBeNull();
  });

  it("does not count the same answer twice", () => {
    expect(follow([at(0, 0), at(0, 0), at(10, 100), at(10, 100)]).length).toBe(2);
  });

  it("does not promise an end while the speed jumps", () => {
    const jumps = [at(0, 0), at(10, 10), at(20, 20), at(30, 600)];
    const pace = paceOf(follow(jumps), at(30, 600), 30_000);
    expect(pace?.speed).toBeGreaterThan(0);
    expect(pace?.left).toBeNull();
  });

  it("says nothing about a stop, and nothing once the computer is silent", () => {
    const stops = [0, 10, 20, 30].map((time) => at(time, 100));
    expect(paceOf(follow(stops), at(30, 100), 30_000)?.left).toBeNull();
    expect(paceOf(follow(even), at(30, 300), 95_000)).toBeNull();
  });

  it("begins again after a pause and when less is there than before", () => {
    expect(follow([...even, at(40, 300, { held: true })])).toEqual([]);
    expect(follow([...even, at(40, 5)])).toEqual([{ heardMs: 40_000, done: 5 }]);
  });

  it("looks at the last two minutes only", () => {
    const long = Array.from({ length: 40 }, (_, step) => at(step * 10, step));
    expect(follow(long)[0]?.heardMs).toBe((390 - 120) * 1000);
  });
});

it("rounds what is a guess anyway", () => {
  expect([0, 7, 43, 12_345, 987_654].map(roughly)).toEqual([0, 7, 43, 12_000, 990_000]);
  expect(roughTime(5)).not.toBe("");
  expect(roughTime(2 * 3600)).toContain("2");
});

describe("a page with a running backup", () => {
  const run = async () => {
    const answer: unknown = await (await fetch("/api/v1/overview")).json();
    if (typeof answer !== "object" || answer === null || !("running" in answer)) throw new Error();
    const first: unknown = Array.isArray(answer.running) ? answer.running[0] : null;
    if (typeof first !== "object" || first === null || !("id" in first)) throw new Error("none");
    return Number(first.id);
  };

  it("shows the part, that the rest is not known yet, and both in the tab", async () => {
    serveInvented({ live: true, runSeconds: 3_000 });
    await show(<Overview />);
    const bar = document.querySelector("progress");
    expect(bar?.value).toBeCloseTo(1 / 3, 1);
    expect(shown()).toContain(text("live.counting"));
    expect(document.title).toMatch(/^33\s?%/);
    const id = await run();
    clear();
    await show(<RunPage id={id} />);
    await settle();
    expect(document.title).toMatch(/^33\s?%/);
  });

  it("has a bar without a number when nobody knows how much there is", async () => {
    serveInvented({ live: true, runSeconds: 3_000 });
    const answer: unknown = await (await fetch("/api/v1/overview")).json();
    const without: unknown = JSON.parse(
      JSON.stringify(answer, (key, value: unknown) => (key === "expected" ? undefined : value)),
    );
    serveInvented({ live: true, runSeconds: 3_000 }, ({ path }) =>
      path === "/overview" ? Response.json(without) : undefined,
    );
    await show(<Overview />);
    expect(document.querySelector("progress")?.hasAttribute("value")).toBe(false);
    expect(shown()).not.toContain(text("live.counting"));
    expect(document.title).not.toContain("%");
  });
});
