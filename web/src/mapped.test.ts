import { describe, expect, it } from "vitest";

import { mapped } from "./mapped";

const folder = (sizes: number[], totalBytes = sizes.reduce((sum, size) => sum + size, 0)) => ({
  items: sizes.map((bytes, at) => ({ path: `/${String(at)}`, isFolder: true, bytes, files: 1 })),
  totalBytes,
});
const names = (sizes: number[], total?: number, width = 600, height = 400) =>
  mapped(folder(sizes, total), width, height).tiles.map(({ item }) => item?.path ?? "rest");

describe("mapped", () => {
  it("shows what is large and gathers the rest", () => {
    expect(names([500, 300])).toEqual(["/0", "/1"]);
    // The server names no more than fifty items; what is missing to the total is there too.
    expect(names([500, 300], 1000)).toEqual(["/0", "/1", "rest"]);
    expect(names([500, 300], 5000)[0]).toBe("rest");
  });

  it("keeps every named area large enough for a finger, also on a phone", () => {
    const sizes = Array.from({ length: 50 }, (_, at) => 1000 / (at + 1));
    for (const [width, height] of [
      [300, 400],
      [700, 440],
    ] as const) {
      const { tiles } = mapped(folder(sizes), width, height);
      expect(tiles.length).toBeGreaterThan(3);
      expect(tiles.filter(({ item }) => item === null)).toHaveLength(1);
      for (const { item, area } of tiles) {
        if (item) expect(Math.min(area.width, area.height)).toBeGreaterThanOrEqual(44);
      }
      const all = tiles.reduce((sum, { bytes }) => sum + bytes, 0);
      expect(all).toBeCloseTo(sizes.reduce((sum, size) => sum + size, 0));
    }
  });

  it("says how much is too little for an area, instead of hiding something large for it", () => {
    const { tiles, unseen } = mapped(folder([1000, 1000], 2001), 600, 400);
    expect(tiles).toHaveLength(2);
    expect(unseen).toBe(1);
  });

  it("has nothing to show of an empty folder", () => {
    expect(names([])).toEqual([]);
    expect(names([0, 0])).toEqual([]);
  });
});
