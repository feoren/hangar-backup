import { describe, expect, it } from "vitest";

import { chooseAll, dropAll, isCovered, summary, toggle, type Picked } from "./selection";

const folder: Picked = { path: "C:/me", type: "directory", size: null };
const inside: Picked = { path: "C:/me/a.txt", type: "file", size: 10 };
const other: Picked = { path: "C:/other.txt", type: "file", size: 5 };

describe("selection", () => {
  it("lets a chosen folder hold what is in it", () => {
    const chosen = toggle(toggle([], inside), folder);
    expect(chosen).toEqual([folder]);
    expect(isCovered(chosen, inside.path)).toBe(true);
    // Covered is not chosen on its own, and cannot be taken out alone.
    expect(toggle(chosen, inside)).toEqual([folder]);
    expect(toggle(chosen, folder)).toEqual([]);
  });

  it("chooses and drops all of a folder, keeping the rest", () => {
    const chosen = chooseAll([other], [folder, inside]);
    expect(chosen).toEqual([other, folder]);
    expect(dropAll(chosen, [folder, inside])).toEqual([other]);
  });

  it("sums up files and folders", () => {
    expect(summary([folder, inside, other])).toEqual({ files: 2, folders: 1, bytes: 15 });
  });
});
