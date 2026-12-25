// What changed between two texts: line by line, and within a line word by word. It runs in the
// browser with files somebody else wrote, so the work has a limit: what goes beyond it is shown as
// one changed block instead of an exact one, never as a page that hangs.

/** Lines that are the same on both sides, or a block that is not. Ends are exclusive. */
export interface Block {
  same: boolean;
  before: [from: number, to: number];
  after: [from: number, to: number];
}

export interface TextDiff {
  before: string[];
  after: string[];
  blocks: Block[];
  /** Why no block is marked although the texts are not the same. */
  onlyLineEnds: boolean;
}

/** More lines than this on one side are not compared. */
export const MOST_LINES = 50_000;

/** So many steps the exact search takes for one pair of texts, and for one pair of lines. */
const LINE_STEPS = 3_000_000;
const WORD_STEPS = 60_000;
/** The most differences the exact search follows within one stretch; its memory grows with their
 * square. */
const MOST_EDITS = 1200;
/** Stretches between unique lines are split again, no deeper than this. */
const MOST_DEPTH = 24;

/** The lines of a text, whichever system wrote it. A last line break does not begin a new line. */
export function linesOf(text: string): string[] {
  if (text === "") return [];
  const lines = text.split(/\r\n|\r|\n/);
  if (lines.at(-1) === "") lines.pop();
  return lines;
}

interface Budget {
  steps: number;
}

/** Equal parts get the same number, so that comparing two of them is comparing two numbers. */
function numbered(before: string[], after: string[]): [Int32Array, Int32Array] {
  const numbers = new Map<string, number>();
  const all = (parts: string[]) =>
    Int32Array.from(parts, (part) => {
      const known = numbers.get(part);
      if (known !== undefined) return known;
      numbers.set(part, numbers.size);
      return numbers.size - 1;
    });
  return [all(before), all(after)];
}

interface Stretch {
  a0: number;
  a1: number;
  b0: number;
  b1: number;
  depth: number;
}

/** For every part of `a` the one of `b` it stands for, or -1. The partners only ever go up. */
function partners(a: Int32Array, b: Int32Array, budget: Budget): Int32Array {
  const partner = new Int32Array(a.length).fill(-1);
  const open: Stretch[] = [{ a0: 0, a1: a.length, b0: 0, b1: b.length, depth: 0 }];
  for (let stretch = open.pop(); stretch; stretch = open.pop()) {
    let { a0, a1, b0, b1 } = stretch;
    while (a0 < a1 && b0 < b1 && a[a0] === b[b0]) {
      partner[a0] = b0;
      a0 += 1;
      b0 += 1;
    }
    while (a0 < a1 && b0 < b1 && a[a1 - 1] === b[b1 - 1]) {
      a1 -= 1;
      b1 -= 1;
      partner[a1] = b1;
    }
    if (a0 === a1 || b0 === b1) continue;
    const { depth } = stretch;
    const fixed = depth < MOST_DEPTH ? anchors(a, b, { a0, a1, b0, b1, depth }) : [];
    if (fixed.length === 0) {
      shortest(a, b, { a0, a1, b0, b1, depth }, partner, budget);
      continue;
    }
    let [lastA, lastB] = [a0, b0];
    for (const [inA, inB] of fixed) {
      partner[inA] = inB;
      open.push({ a0: lastA, a1: inA, b0: lastB, b1: inB, depth: depth + 1 });
      [lastA, lastB] = [inA + 1, inB + 1];
    }
    open.push({ a0: lastA, a1, b0: lastB, b1, depth: depth + 1 });
  }
  return partner;
}

/** What there is exactly once on either side, in the longest order both agree on (patience diff).
 * It holds a long text together before the exact search begins. */
function anchors(a: Int32Array, b: Int32Array, { a0, a1, b0, b1 }: Stretch): [number, number][] {
  const once = (parts: Int32Array, from: number, to: number) => {
    // -1 for what is there more than once.
    const places = new Map<number, number>();
    for (let at = from; at < to; at += 1) {
      const part = parts[at] ?? -1;
      places.set(part, places.has(part) ? -1 : at);
    }
    return places;
  };
  const [inA, inB] = [once(a, a0, a1), once(b, b0, b1)];
  const pairs: [number, number][] = [];
  // In the order of `a`: a map keeps the order in which its keys came.
  for (const [part, at] of inA) {
    const other = inB.get(part);
    if (at !== -1 && other !== undefined && other !== -1) pairs.push([at, other]);
  }
  // The longest rising row of places in `b`.
  const ends: number[] = [];
  const previous: number[] = [];
  const placeAt = (index: number | undefined) =>
    index === undefined ? -1 : (pairs[index]?.[1] ?? -1);
  pairs.forEach(([, place], index) => {
    let [low, high] = [0, ends.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (placeAt(ends[middle]) < place) low = middle + 1;
      else high = middle;
    }
    previous.push(low === 0 ? -1 : (ends[low - 1] ?? -1));
    ends[low] = index;
  });
  const row: [number, number][] = [];
  for (let at = ends.at(-1) ?? -1; at !== -1; at = previous[at] ?? -1) {
    const pair = pairs[at];
    if (pair) row.push(pair);
  }
  return row.reverse();
}

/** The shortest way from one side to the other (Myers 1986, "An O(ND) Difference Algorithm").
 * Leaves the stretch without partners when it takes more than the budget. */
function shortest(
  a: Int32Array,
  b: Int32Array,
  { a0, a1, b0, b1 }: Stretch,
  partner: Int32Array,
  budget: Budget,
) {
  const [n, m] = [a1 - a0, b1 - b0];
  const most = Math.min(n + m, MOST_EDITS);
  const middle = most + 1;
  const reach = new Int32Array(2 * most + 3);
  const trace: Int32Array[] = [];
  const at = (row: Int32Array, index: number) => row[index] ?? 0;
  for (let edits = 0; edits <= most; edits += 1) {
    // Row `edits` holds what was reached with one edit less, from -edits to edits.
    trace.push(reach.slice(middle - edits, middle + edits + 1));
    for (let k = -edits; k <= edits; k += 2) {
      const down =
        k === -edits || (k !== edits && at(reach, middle + k - 1) < at(reach, middle + k + 1));
      let x = down ? at(reach, middle + k + 1) : at(reach, middle + k - 1) + 1;
      const start = x;
      while (x < n && x - k < m && a[a0 + x] === b[b0 + x - k]) x += 1;
      budget.steps -= 1 + x - start;
      reach[middle + k] = x;
      if (x >= n && x - k >= m) {
        back(trace, n, m, (inA, inB) => {
          partner[a0 + inA] = b0 + inB;
        });
        return;
      }
    }
    if (budget.steps <= 0) return;
  }
}

/** Follows the way back and names every pair on it. */
function back(trace: Int32Array[], n: number, m: number, pair: (inA: number, inB: number) => void) {
  let [x, y] = [n, m];
  for (let edits = trace.length - 1; edits >= 0; edits -= 1) {
    const row = trace[edits] ?? new Int32Array();
    const reached = (k: number) => row[k + edits] ?? 0;
    const k = x - y;
    const down = k === -edits || (k !== edits && reached(k - 1) < reached(k + 1));
    const from = down ? k + 1 : k - 1;
    const fromX = edits === 0 ? 0 : reached(from);
    const fromY = edits === 0 ? 0 : fromX - from;
    while (x > fromX && y > fromY && (edits === 0 || x > (down ? fromX : fromX + 1))) {
      x -= 1;
      y -= 1;
      pair(x, y);
    }
    [x, y] = [fromX, fromY];
  }
}

function blocksOf(partner: Int32Array, after: number): Block[] {
  const blocks: Block[] = [];
  let [a, b] = [0, 0];
  while (a < partner.length || b < after) {
    const [fromA, fromB] = [a, b];
    while (a < partner.length && partner[a] === b) {
      a += 1;
      b += 1;
    }
    if (a > fromA) {
      blocks.push({ same: true, before: [fromA, a], after: [fromB, b] });
      continue;
    }
    while (a < partner.length && partner[a] === -1) a += 1;
    b = a < partner.length ? (partner[a] ?? after) : after;
    blocks.push({ same: false, before: [fromA, a], after: [fromB, b] });
  }
  return blocks;
}

interface Cut {
  /** Whether one of them is only the beginning of its file. */
  cut: boolean;
}

/** `null` when there are too many lines. */
export function compareTexts(before: string, after: string, { cut }: Cut): TextDiff | null {
  const [old, young] = [linesOf(before), linesOf(after)];
  if (old.length > MOST_LINES || young.length > MOST_LINES) return null;
  const partner = partners(...numbered(old, young), { steps: LINE_STEPS });
  const blocks = blocksOf(partner, young.length);
  // Where a text was cut off, the other one seems to go on: that is no change.
  if (cut && blocks.length > 1 && blocks.at(-1)?.same === false) blocks.pop();
  return {
    before: old,
    after: young,
    blocks,
    onlyLineEnds: before !== after && !cut && blocks.every(({ same }) => same),
  };
}

/** How many lines are gone and how many are new. */
export function changedLines({ blocks }: TextDiff): { removed: number; added: number } {
  const all = { removed: 0, added: 0 };
  for (const { same, before, after } of blocks) {
    if (same) continue;
    all.removed += before[1] - before[0];
    all.added += after[1] - after[0];
  }
  return all;
}

/** A piece of a line; `changed` is not on the other side. */
export interface Piece {
  text: string;
  changed: boolean;
}

/** Words, runs of spaces, and every other sign by itself, as also every one of the scripts that
 * write without spaces. */
const WORDS =
  /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}]|[\p{L}\p{M}\p{N}_]+|\s+|[^]/gu;

const MOST_WORDS = 600;
/** Two lines with less in common than this are two different lines, not one that changed. */
const LIKE = 0.35;

/** The pieces of a line on both sides, or `null` when the lines have too little in common for
 * marking single words. */
export function compareLines(before: string, after: string): [Piece[], Piece[]] | null {
  const [old, young] = [before.match(WORDS) ?? [], after.match(WORDS) ?? []];
  if (old.length === 0 || young.length === 0) return null;
  if (old.length > MOST_WORDS || young.length > MOST_WORDS) return null;
  const partner = partners(...numbered(old, young), { steps: WORD_STEPS });
  const met = new Set(partner);
  const letters = (words: string[]) => words.reduce((sum, word) => sum + word.trim().length, 0);
  const common = letters(old.filter((_, at) => partner[at] !== -1));
  if (common < LIKE * Math.max(letters(old), letters(young))) return null;
  return [pieces(old, (at) => partner[at] === -1), pieces(young, (at) => !met.has(at))];
}

function pieces(words: string[], isChanged: (at: number) => boolean): Piece[] {
  const all: Piece[] = [];
  words.forEach((text, at) => {
    const changed = isChanged(at);
    const last = all.at(-1);
    if (last?.changed === changed) last.text += text;
    else all.push({ text, changed });
  });
  return all;
}

const LONGEST_LINE = 1000;
const LEAD = 80;

/** Of very long lines, as in a file on a single line, the part around their first difference. */
export function shortened(line: string, other: string): string {
  if (line.length <= LONGEST_LINE) return line;
  let same = 0;
  while (same < line.length && line[same] === other[same]) same += 1;
  const from = same === line.length ? 0 : Math.max(0, same - LEAD);
  const part = line.slice(from, from + LONGEST_LINE);
  return `${from > 0 ? "…" : ""}${part}${from + LONGEST_LINE < line.length ? "…" : ""}`;
}
