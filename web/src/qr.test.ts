import { expect, it } from "vitest";

import { qrCode } from "./qr";

const drawn = (text: string) =>
  qrCode(text).map((row) => row.map((dark) => (dark ? "#" : ".")).join(""));

it("draws the picture a reader understands", () => {
  // Checked once with a reader (jsQR), like texts of every length up to version 20.
  expect(drawn("HELLO")).toEqual([
    "#######.##.#..#######",
    "#.....#..##.#.#.....#",
    "#.###.#..####.#.###.#",
    "#.###.#.#..#..#.###.#",
    "#.###.#.#...#.#.###.#",
    "#.....#.#.##..#.....#",
    "#######.#.#.#.#######",
    "........#####........",
    "#...#.######.#####..#",
    "...###..#.###..#.####",
    "#.##..#.#.##..###..#.",
    "###..#...#...##.#....",
    "..#.###..#..###...##.",
    "........###.###..#.##",
    "#######.##..##...#.#.",
    "#.....#....##..#...#.",
    "#.###.#.#..#..###.#.#",
    "#.###.#....##....#.##",
    "#.###.#..###..####...",
    "#.....#..#...##......",
    "#######.#...#####.#.#",
  ]);
});

it("grows with the text and says when it is too long", () => {
  for (const length of [1, 14, 15, 26, 100, 213, 500]) {
    const rows = qrCode("x".repeat(length));
    expect(rows.length % 4).toBe(1);
    for (const row of rows) expect(row.length).toBe(rows.length);
  }
  expect(qrCode("x".repeat(500)).length).toBeGreaterThan(qrCode("x".repeat(100)).length);
  expect(() => qrCode("x".repeat(3000))).toThrow();
});
