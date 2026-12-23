import { expect, it } from "vitest";

import type { StorageDay } from "./api";
import { stretches } from "./Charts";
import { grouped, outlook } from "./outlook";

const GB = 1_000_000_000;
const measured = (days: number, growth: number): StorageDay[] =>
  Array.from({ length: days }, (_, day) => ({
    day,
    storedBytes: 100 * GB + day * growth,
    freeBytes: null,
  }));

it("counts the groups of days back from today and leaves out none", () => {
  expect(grouped(21, 7)).toEqual([
    { from: 0, length: 7 },
    { from: 7, length: 7 },
    { from: 14, length: 7 },
  ]);
  const year = grouped(365, 7);
  expect(year[0]).toEqual({ from: 0, length: 8 });
  expect(year.at(-1)).toEqual({ from: 358, length: 7 });
  expect(year.reduce((sum, { length }) => sum + length, 0)).toBe(365);
});

it("says when the space is full only after enough days", () => {
  expect(outlook([], 50 * GB)).toBeNull();
  expect(outlook(measured(13, GB), 50 * GB)).toBeNull();
  expect(outlook(measured(30, GB), null)).toBeNull();
  // Many points of a few days say as little as a few points.
  expect(outlook(measured(30, GB).slice(0, 10), 50 * GB)).toBeNull();
  const soon = outlook(measured(30, GB), 50 * GB);
  expect(soon?.when).toBe("days");
  expect(soon?.days).toBeCloseTo(50);
});

it("looks further ahead less precisely, and not at all when nothing grows", () => {
  expect(outlook(measured(30, GB), 300 * GB)?.when).toBe("months");
  expect(outlook(measured(30, GB), 3000 * GB)?.when).toBe("years");
  expect(outlook(measured(30, 0), 50 * GB)).toBeNull();
  expect(outlook(measured(30, -GB), 50 * GB)).toBeNull();
});

it("breaks a line where nobody measured", () => {
  expect(stretches([null, 1, 2, null, 0, null, 5])).toEqual([
    { from: 1, values: [1, 2] },
    { from: 4, values: [0] },
    { from: 6, values: [5] },
  ]);
  expect(stretches([null, null])).toEqual([]);
});
