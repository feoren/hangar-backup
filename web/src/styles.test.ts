// Rules of the style sheet that no test of a page can see, as those have no layout.

import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

const css = readFileSync("src/styles.css", "utf8");

/** What stands inside the braces after `head`, for each time it is written. */
function blocks(head: string): string[] {
  const found: string[] = [];
  for (let at = css.indexOf(head); at !== -1; at = css.indexOf(head, at + 1)) {
    const start = css.indexOf("{", at) + 1;
    let [end, depth] = [start, 1];
    for (; depth > 0 && end < css.length; end += 1) {
      if (css[end] === "{") depth += 1;
      if (css[end] === "}") depth -= 1;
    }
    found.push(css.slice(start, end - 1));
  }
  return found;
}

it("lays out a list of backups by the width of the list and not of the window", () => {
  expect(css).toMatch(/\.lists \{[^}]*container: lists \/ inline-size/);
  expect(blocks("@container lists").join("\n")).toMatch(/\.by-moment \.row \{/);
  expect(blocks("@media (max-width: 760px)").join("\n")).not.toMatch(/\.row \{\s*grid/);
});

it("gives a finger 44 px for the period and for the three dots in a list", () => {
  const touch = blocks("@media (pointer: coarse)").join("\n");
  expect(touch).toMatch(/\.segments button[^{]*\{\s*min-height: 44px/);
  expect(touch).toMatch(/\.rows \.more-menu > summary[^{]*\{\s*width: 44px;\s*height: 44px/);
});

it("lets the name of a file that opens something break, as it is a button", () => {
  expect(blocks(".entry .entry-open {").join("\n")).toMatch(/white-space: normal/);
});

it("holds no rules for a heading that is gone", () => {
  expect(css).not.toContain(".section-head");
});
