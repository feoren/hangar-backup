// A QR code for a short text, made here so its secret never leaves the page (ISO/IEC 18004). Only
// what an address for an authenticator app needs: bytes, error correction level M, versions 1 to
// 20. Written for this page instead of a package: the only use is one picture of one text.

/** For level M, by version from 1 on. */
const CHECK_BYTES = [
  10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26,
];
const BLOCKS = [1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16];

/** All modules that carry data or check bytes, in bits. */
function dataBits(version: number): number {
  let bits = (16 * version + 128) * version + 64;
  if (version >= 2) {
    const patterns = Math.floor(version / 7) + 2;
    bits -= (25 * patterns - 10) * patterns - 55;
    if (version >= 7) bits -= 36;
  }
  return bits;
}

interface Layout {
  version: number;
  check: number;
  blocks: number;
  /** Bytes for the text and its length. */
  data: number;
}

function layoutFor(length: number): Layout {
  for (const [index, check] of CHECK_BYTES.entries()) {
    const version = index + 1;
    const blocks = BLOCKS[index] ?? 1;
    const data = Math.floor(dataBits(version) / 8) - check * blocks;
    // Four bits say that bytes follow, then how many.
    const head = version < 10 ? 12 : 20;
    if (length * 8 + head <= data * 8) return { version, check, blocks, data };
  }
  throw new RangeError("the text is too long for a QR code");
}

/** Product in the field of 256 elements that the check bytes are counted in. */
function times(one: number, other: number): number {
  let product = 0;
  for (let bit = 7; bit >= 0; bit -= 1) {
    product = (product << 1) ^ ((product >>> 7) * 0x11d);
    product ^= ((other >>> bit) & 1) * one;
  }
  return product;
}

function divisor(degree: number): number[] {
  const result: number[] = Array.from({ length: degree }, (_, index) =>
    index === degree - 1 ? 1 : 0,
  );
  let root = 1;
  for (let step = 0; step < degree; step += 1) {
    for (let at = 0; at < degree; at += 1) {
      result[at] = times(result[at] ?? 0, root) ^ (result[at + 1] ?? 0);
    }
    root = times(root, 2);
  }
  return result;
}

function checkBytes(data: number[], by: number[]): number[] {
  const rest = by.map(() => 0);
  for (const byte of data) {
    const factor = byte ^ (rest.shift() ?? 0);
    rest.push(0);
    for (const [at, part] of by.entries()) rest[at] = (rest[at] ?? 0) ^ times(part, factor);
  }
  return rest;
}

/** The text with its length, filled up, in blocks that take turns, then their check bytes. */
function codewords(text: Uint8Array, { version, check, blocks, data }: Layout): number[] {
  const bits: number[] = [];
  const put = (value: number, length: number) => {
    for (let bit = length - 1; bit >= 0; bit -= 1) bits.push((value >>> bit) & 1);
  };
  put(4, 4);
  put(text.length, version < 10 ? 8 : 16);
  for (const byte of text) put(byte, 8);
  put(0, Math.min(4, data * 8 - bits.length));
  put(0, (8 - (bits.length % 8)) % 8);
  for (let pad = 0xec; bits.length < data * 8; pad ^= 0xec ^ 0x11) put(pad, 8);
  const bytes = Array.from({ length: data }, (_, at) =>
    bits.slice(at * 8, at * 8 + 8).reduce((byte, bit) => (byte << 1) | bit, 0),
  );

  // The last blocks are one byte longer when the bytes do not come out even.
  const short = Math.floor(data / blocks);
  const longer = data % blocks;
  const by = divisor(check);
  let from = 0;
  const parts = Array.from({ length: blocks }, (_, at) => {
    const own = bytes.slice(from, from + short + (at >= blocks - longer ? 1 : 0));
    from += own.length;
    return { own, extra: checkBytes(own, by) };
  });
  const turns = (length: number, of: (part: (typeof parts)[number]) => number[]) =>
    Array.from({ length }, (_, at) => parts.map((part) => of(part)[at]))
      .flat()
      .filter((byte) => byte !== undefined);
  return [...turns(short + 1, ({ own }) => own), ...turns(check, ({ extra }) => extra)];
}

function alignments(version: number): number[] {
  if (version === 1) return [];
  const many = Math.floor(version / 7) + 2;
  const step = Math.ceil((version * 4 + 4) / (many * 2 - 2)) * 2;
  const last = version * 4 + 10;
  return [6, ...Array.from({ length: many - 1 }, (_, at) => last - (many - 2 - at) * step)];
}

const MASKS: ((x: number, y: number) => boolean)[] = [
  (x, y) => (x + y) % 2 === 0,
  (_, y) => y % 2 === 0,
  (x) => x % 3 === 0,
  (x, y) => (x + y) % 3 === 0,
  (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0,
  (x, y) => ((x * y) % 2) + ((x * y) % 3) === 0,
  (x, y) => (((x * y) % 2) + ((x * y) % 3)) % 2 === 0,
  (x, y) => (((x + y) % 2) + ((x * y) % 3)) % 2 === 0,
];

/** A square of modules, `true` for a dark one, and which of them are fixed. */
class Grid {
  readonly size: number;
  private readonly dark: boolean[];
  private readonly fixed: boolean[];

  constructor(readonly version: number) {
    this.size = version * 4 + 17;
    this.dark = Array.from({ length: this.size ** 2 }, () => false);
    this.fixed = [...this.dark];
  }

  get(x: number, y: number) {
    return this.dark[y * this.size + x] ?? false;
  }

  isFixed(x: number, y: number) {
    return this.fixed[y * this.size + x] ?? false;
  }

  set(x: number, y: number, dark: boolean) {
    this.dark[y * this.size + x] = dark;
  }

  fix(x: number, y: number, dark: boolean) {
    if (x < 0 || y < 0 || x >= this.size || y >= this.size) return;
    this.set(x, y, dark);
    this.fixed[y * this.size + x] = true;
  }

  rows(): boolean[][] {
    return Array.from({ length: this.size }, (_, y) =>
      Array.from({ length: this.size }, (_, x) => this.get(x, y)),
    );
  }
}

/** Everything a reader finds its way with. */
function drawFixed(grid: Grid) {
  const { size, version } = grid;
  for (let at = 0; at < size; at += 1) {
    grid.fix(6, at, at % 2 === 0);
    grid.fix(at, 6, at % 2 === 0);
  }
  for (const [cx, cy] of [
    [3, 3],
    [size - 4, 3],
    [3, size - 4],
  ] as const) {
    for (let dy = -4; dy <= 4; dy += 1) {
      for (let dx = -4; dx <= 4; dx += 1) {
        const ring = Math.max(Math.abs(dx), Math.abs(dy));
        grid.fix(cx + dx, cy + dy, ring !== 2 && ring !== 4);
      }
    }
  }
  const places = alignments(version);
  const last = places.length - 1;
  for (const [row, cy] of places.entries()) {
    for (const [column, cx] of places.entries()) {
      // Three corners have a finder already.
      const corner = [row, column].every((at) => at === 0 || at === last);
      if (corner && !(row === last && column === last)) continue;
      for (let dy = -2; dy <= 2; dy += 1) {
        for (let dx = -2; dx <= 2; dx += 1) {
          grid.fix(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
  }
  drawMask(grid, 0);
  if (version < 7) return;
  let rest = version;
  for (let step = 0; step < 12; step += 1) rest = (rest << 1) ^ ((rest >>> 11) * 0x1f25);
  const bits = (version << 12) | rest;
  for (let at = 0; at < 18; at += 1) {
    const dark = ((bits >>> at) & 1) === 1;
    const [far, near] = [size - 11 + (at % 3), Math.floor(at / 3)];
    grid.fix(far, near, dark);
    grid.fix(near, far, dark);
  }
}

/** Level M is written as 0, so the mask alone is the number here. */
function drawMask(grid: Grid, mask: number) {
  let rest = mask;
  for (let step = 0; step < 10; step += 1) rest = (rest << 1) ^ ((rest >>> 9) * 0x537);
  const bits = ((mask << 10) | rest) ^ 0x5412;
  const bit = (at: number) => ((bits >>> at) & 1) === 1;
  const { size } = grid;
  for (let at = 0; at <= 5; at += 1) grid.fix(8, at, bit(at));
  grid.fix(8, 7, bit(6));
  grid.fix(8, 8, bit(7));
  grid.fix(7, 8, bit(8));
  for (let at = 9; at < 15; at += 1) grid.fix(14 - at, 8, bit(at));
  for (let at = 0; at < 8; at += 1) grid.fix(size - 1 - at, 8, bit(at));
  for (let at = 8; at < 15; at += 1) grid.fix(8, size - 15 + at, bit(at));
  grid.fix(8, size - 8, true);
}

/** Up and down in pairs of columns, from the right. */
function drawData(grid: Grid, bytes: number[]) {
  let at = 0;
  for (let right = grid.size - 1; right >= 1; right -= 2) {
    // The column of the timing pattern is left out.
    if (right === 6) right = 5;
    for (let step = 0; step < grid.size; step += 1) {
      const up = ((right + 1) & 2) === 0;
      const y = up ? grid.size - 1 - step : step;
      for (const x of [right, right - 1]) {
        if (grid.isFixed(x, y)) continue;
        grid.set(x, y, (((bytes[at >>> 3] ?? 0) >>> (7 - (at & 7))) & 1) === 1);
        at += 1;
      }
    }
  }
}

function turnMask(grid: Grid, mask: number) {
  const turns = MASKS[mask];
  for (let y = 0; y < grid.size; y += 1) {
    for (let x = 0; x < grid.size; x += 1) {
      if (!grid.isFixed(x, y) && turns?.(x, y)) grid.set(x, y, !grid.get(x, y));
    }
  }
}

/** How hard a picture is to read: long runs, blocks, false finders, too dark or too light. */
function penalty(rows: boolean[][]): number {
  const size = rows.length;
  const columns = rows.map((_, x) => rows.map((row) => row[x] ?? false));
  let sum = 0;
  for (const line of [...rows, ...columns]) {
    const said = line.map((dark) => (dark ? "1" : "0")).join("");
    for (const [run] of said.matchAll(/0{5,}|1{5,}/g)) sum += run.length - 2;
    for (const finder of ["10111010000", "00001011101"]) {
      for (let at = said.indexOf(finder); at >= 0; at = said.indexOf(finder, at + 1)) sum += 40;
    }
  }
  let dark = 0;
  for (const [y, row] of rows.entries()) {
    for (const [x, own] of row.entries()) {
      if (own) dark += 1;
      const below = rows[y + 1];
      if (x + 1 < size && below && row[x + 1] === own && below[x] === own && below[x + 1] === own) {
        sum += 3;
      }
    }
  }
  return sum + Math.floor(Math.abs((dark * 20) / size ** 2 - 10)) * 10;
}

/** The modules of the code in rows, `true` for a dark one, without the quiet edge around it. */
export function qrCode(text: string): boolean[][] {
  const bytes = new TextEncoder().encode(text);
  const layout = layoutFor(bytes.length);
  const grid = new Grid(layout.version);
  drawFixed(grid);
  drawData(grid, codewords(bytes, layout));
  let best = { mask: 0, penalty: Infinity };
  for (const mask of MASKS.keys()) {
    turnMask(grid, mask);
    drawMask(grid, mask);
    const found = penalty(grid.rows());
    if (found < best.penalty) best = { mask, penalty: found };
    turnMask(grid, mask);
  }
  turnMask(grid, best.mask);
  drawMask(grid, best.mask);
  return grid.rows();
}
