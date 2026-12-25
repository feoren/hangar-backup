import { afterEach, describe, expect, it } from "vitest";

import { isPlain, PLAIN_VIEW, rememberedView, rememberView, viewOf } from "./overviewView";

afterEach(() => {
  localStorage.clear();
});

describe("how the overview looks here", () => {
  it("is remembered", () => {
    expect(rememberedView()).toEqual(PLAIN_VIEW);
    const view = viewOf({
      size: "compact",
      order: ["storage", "devices", "protection"],
      hidden: ["storage"],
    });
    rememberView(view);
    expect(rememberedView()).toEqual(view);
    expect(isPlain(view)).toBe(false);
    expect(isPlain(PLAIN_VIEW)).toBe(true);
  });

  it("is the usual one for whatever else the browser kept", () => {
    for (const stored of [null, 3, "x", [], {}, { size: 1, order: "storage", hidden: { a: 1 } }]) {
      expect(viewOf(stored)).toEqual(PLAIN_VIEW);
    }
    localStorage.setItem("hangar-backup-overview", "{no json");
    expect(rememberedView()).toEqual(PLAIN_VIEW);
  });

  it("knows no other cards and puts one it misses where it usually is", () => {
    const view = viewOf({ order: ["storage", "weather", "protection"], hidden: ["weather"] });
    expect(view.order).toEqual(["storage", "protection", "devices"]);
    expect(view.hidden).toEqual([]);
  });

  it("never does without the computers", () => {
    expect(viewOf({ hidden: ["devices", "protection"] }).hidden).toEqual(["protection"]);
  });
});
