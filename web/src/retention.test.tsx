// What the rules for keeping come to, below their fields.

import { afterEach, beforeEach, expect, it } from "vitest";

import { App } from "./App";
import { spanText } from "./RetentionPreview";
import { clear, problem, serveInvented, show, type } from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/jobs/1/edit");
  localStorage.clear();
  sessionStorage.clear();
});
afterEach(clear);

const reach = () => document.querySelector(".reach")?.textContent ?? "";
const fill = (values: [string, string]) => {
  const fields = document.querySelectorAll<HTMLInputElement>(".retention input");
  values.forEach((value, index) => {
    const field = fields[index];
    if (field) type(field, value);
  });
};
const start = (whole: string) => whole.split("|")[0] ?? "";

it("says while typing how far back it goes, with the room as an estimate", async () => {
  serveInvented();
  await show(<App />);
  expect(reach()).toContain(spanText({ kind: "about", days: 90 }));
  expect(reach()).toContain(start(text("retention.room", { size: "|" })));
  fill(["", "400"]);
  expect(reach()).toContain(spanText({ kind: "about", days: 400 }));
  fill(["", ""]);
  expect(reach()).toContain(text("retention.reach.all"));
  expect(reach()).toContain(start(text("retention.room.grows", { size: "|" })));
  // Half typed or impossible: better nothing than something wrong.
  fill(["0", ""]);
  expect(reach()).toBe("");
});

it("names no room for a new job, or when the figures did not come", async () => {
  const room = start(text("retention.room", { size: "|" }));
  serveInvented();
  history.replaceState(null, "", "/devices/1/new-job");
  await show(<App />);
  expect(reach()).not.toBe("");
  expect(reach()).not.toContain(room);
  clear();
  history.replaceState(null, "", "/jobs/1/edit");
  serveInvented({}, ({ path }) =>
    path.startsWith("/statistics/storage") ? problem(500, "other") : undefined,
  );
  await show(<App />);
  expect(reach()).toContain(spanText({ kind: "about", days: 90 }));
  expect(reach()).not.toContain(room);
});

it("writes a span as exact as an estimate may sound", () => {
  expect(spanText({ kind: "about", days: 90 })).toMatch(/90/);
  expect(spanText({ kind: "about", days: 180 })).toMatch(/6/);
  expect(spanText({ kind: "at_least", days: 200 })).toMatch(/6/);
  expect(spanText({ kind: "about", days: 725 + 365 })).toMatch(/3/);
});
