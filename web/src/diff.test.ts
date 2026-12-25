import { describe, expect, it } from "vitest";

import { changedLines, compareLines, compareTexts, linesOf, MOST_LINES, shortened } from "./diff";

const compared = (before: string, after: string, cut = false) => {
  const diff = compareTexts(before, after, { cut });
  if (!diff) throw new Error("too long");
  return diff;
};

/** The difference as text, and that it is one: both sides come out of it whole. */
function said(before: string, after: string): string[] {
  const diff = compared(before, after);
  const [old, young]: [string[], string[]] = [[], []];
  const lines = diff.blocks.flatMap(({ same, before: [a0, a1], after: [b0, b1] }) => {
    old.push(...diff.before.slice(a0, a1));
    young.push(...diff.after.slice(b0, b1));
    if (same) {
      expect(diff.before.slice(a0, a1)).toEqual(diff.after.slice(b0, b1));
      return diff.before.slice(a0, a1).map((line) => `  ${line}`);
    }
    return [
      ...diff.before.slice(a0, a1).map((line) => `- ${line}`),
      ...diff.after.slice(b0, b1).map((line) => `+ ${line}`),
    ];
  });
  expect(old).toEqual(linesOf(before));
  expect(young).toEqual(linesOf(after));
  return lines;
}

/** The length of the longest common row of lines, the slow and certain way. */
function common(a: string[], b: string[]): number {
  let row = new Array<number>(b.length + 1).fill(0);
  for (const one of a) {
    const next = [0];
    b.forEach((other, at) => {
      next.push(one === other ? (row[at] ?? 0) + 1 : Math.max(row[at + 1] ?? 0, next[at] ?? 0));
    });
    row = next;
  }
  return row.at(-1) ?? 0;
}

describe("linesOf", () => {
  it("splits by the line ends of every system and counts none after the last", () => {
    expect(linesOf("a\r\nb\rc\nd\n")).toEqual(["a", "b", "c", "d"]);
    expect(linesOf("a\n\n")).toEqual(["a", ""]);
    expect(linesOf("")).toEqual([]);
  });
});

describe("compareTexts", () => {
  it("names what is gone, what is new and what stayed", () => {
    expect(said("one\ntwo\nthree\nfour", "one\n2\nthree\nfour\nfive")).toEqual([
      "  one",
      "- two",
      "+ 2",
      "  three",
      "  four",
      "+ five",
    ]);
  });

  it("knows an empty text on either side", () => {
    expect(said("", "a\nb")).toEqual(["+ a", "+ b"]);
    expect(said("a\nb", "")).toEqual(["- a", "- b"]);
    expect(compared("", "").blocks).toEqual([]);
  });

  it("finds the shortest way among lines that repeat", () => {
    expect(
      said("a\nb\nc\na\nb\nb\na", "c\nb\na\nb\na\nc").filter((l) => !l.startsWith(" ")),
    ).toHaveLength(5);
  });

  it("always gives both texts back and is as short as it can be without unique lines", () => {
    // A row of numbers that is the same in every run.
    let seed = 7;
    const next = (below: number) => {
      seed = (seed * 48271) % 2147483647;
      return seed % below;
    };
    for (let round = 0; round < 300; round += 1) {
      // Every line twice, so nothing holds the texts together but the exact search.
      const some = () => Array.from({ length: next(14) }, () => "xyz"[next(3)] ?? "x");
      const pad = ["x", "x", "y", "y", "z", "z"];
      const [a, b] = [
        [...some(), ...pad, ...some()],
        [...some(), ...pad, ...some()],
      ];
      const kept = said(a.join("\n"), b.join("\n")).filter((line) => line.startsWith(" "));
      expect(kept).toHaveLength(common(a, b));
    }
  });

  it("says when only the ends of the lines are others", () => {
    const diff = compared("a\nb\n", "a\r\nb\r\n");
    expect(diff.onlyLineEnds).toBe(true);
    expect(changedLines(diff)).toEqual({ removed: 0, added: 0 });
    expect(compared("a\nb", "a\nb").onlyLineEnds).toBe(false);
  });

  it("takes the end of a text that was cut off for no change", () => {
    const [before, after] = ["a\nb\nc\nd", "new\na\nb\nc"];
    expect(changedLines(compared(before, after, true))).toEqual({ removed: 0, added: 1 });
    expect(changedLines(compared(before, after))).toEqual({ removed: 1, added: 1 });
    // Without anything in common the change is all there is.
    expect(changedLines(compared("a", "b", true))).toEqual({ removed: 1, added: 1 });
  });

  it("does not compare more lines than it can", () => {
    const long = "x\n".repeat(MOST_LINES + 1);
    expect(compareTexts(long, "x", { cut: false })).toBeNull();
  });

  it("stays quick with long texts that have nothing or little in common", () => {
    const lines = (count: number, line: (at: number) => string) =>
      Array.from({ length: count }, (_, at) => line(at)).join("\n");
    const start = performance.now();
    const apart = compared(
      lines(MOST_LINES, (at) => `a${String(at)}`),
      lines(MOST_LINES, (at) => `b${String(at)}`),
    );
    expect(apart.blocks).toHaveLength(1);
    // Lines that repeat hold nothing together: the search ends at its limit.
    said(
      lines(MOST_LINES, (at) => String((at * at) % 97)),
      lines(MOST_LINES, (at) => String((at * at * 3) % 89)),
    );
    expect(performance.now() - start).toBeLessThan(5000);
  });

  it("finds single changes in a long text", () => {
    const old = Array.from({ length: 20_000 }, (_, at) => `line ${String(at)}`);
    const young = [...old];
    young[10] = "other";
    young.splice(15_000, 2);
    expect(changedLines(compared(old.join("\n"), young.join("\n")))).toEqual({
      removed: 3,
      added: 1,
    });
  });
});

describe("compareLines", () => {
  const marked = (line: { text: string; changed: boolean }[] | undefined) =>
    line?.map(({ text, changed }) => (changed ? `[${text}]` : text)).join("");

  it("marks the words that are others", () => {
    const both = compareLines("Dinner at 18:00 in Rome", "Dinner at 19:00 in Rome, late");
    expect(marked(both?.[0])).toBe("Dinner at [18]:00 in Rome");
    expect(marked(both?.[1])).toBe("Dinner at [19]:00 in Rome[, late]");
  });

  it("marks single signs where a script knows no spaces", () => {
    const both = compareLines("今日は晴れです", "今日は雨です");
    expect(marked(both?.[1])).toBe("今日は[雨]です");
  });

  it("leaves lines alone that have too little in common, or too many words", () => {
    expect(compareLines("milk and bread", "https://example.org")).toBeNull();
    expect(compareLines("", "a")).toBeNull();
    expect(compareLines("a ".repeat(400), "a ".repeat(401))).toBeNull();
  });
});

describe("shortened", () => {
  it("keeps the part of a long line where the difference is", () => {
    const line = `${"a".repeat(5000)}X${"b".repeat(5000)}`;
    const part = shortened(line, "a".repeat(5000));
    expect(part).toContain("aX");
    expect(part.startsWith("…") && part.endsWith("…")).toBe(true);
    expect(part.length).toBeLessThan(1100);
    expect(shortened("short", "other")).toBe("short");
  });
});
