import { describe, expect, it } from "vitest";

import { treemap } from "./treemap";

describe("treemap", () => {
  it("gives every value its share and fills the whole", () => {
    const values = [6, 6, 4, 3, 2, 2, 1];
    const areas = treemap(values, 600, 400);
    areas.forEach(({ left, top, width, height }, at) => {
      expect(width * height).toBeCloseTo(((values[at] ?? 0) / 24) * 240_000, 3);
      expect(left).toBeGreaterThanOrEqual(-1e-6);
      expect(top).toBeGreaterThanOrEqual(-1e-6);
      expect(left + width).toBeLessThanOrEqual(600 + 1e-6);
      expect(top + height).toBeLessThanOrEqual(400 + 1e-6);
    });
    // As in the paper: none of them is a strip.
    const ratios = areas.map(({ width, height }) => Math.max(width / height, height / width));
    expect(Math.max(...ratios)).toBeLessThan(3);
  });

  it("lays none over another", () => {
    const areas = treemap([50, 30, 30, 20, 9, 5, 3, 1, 1], 320, 420);
    areas.forEach((one, at) => {
      for (const other of areas.slice(at + 1)) {
        const apart =
          one.left + one.width <= other.left + 1e-6 ||
          other.left + other.width <= one.left + 1e-6 ||
          one.top + one.height <= other.top + 1e-6 ||
          other.top + other.height <= one.top + 1e-6;
        expect(apart).toBe(true);
      }
    });
  });

  it("gives nothing to what is empty", () => {
    expect(treemap([], 100, 100)).toEqual([]);
    const [full, empty] = treemap([5, 0], 100, 50);
    expect(full).toEqual({ left: 0, top: 0, width: 100, height: 50 });
    expect((empty?.width ?? 1) * (empty?.height ?? 1)).toBe(0);
    expect(treemap([0, NaN], 10, 10)).toHaveLength(2);
    expect(treemap([1], 0, 10)).toEqual([{ left: 0, top: 0, width: 0, height: 0 }]);
  });
});
