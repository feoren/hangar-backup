// What the storage map shows of a folder: the large items by themselves, the rest as one area.

import type { LargeFolders, LargeItem } from "./suggestions";
import { treemap, type Area } from "./treemap";

/** An area has to be hit with a finger and to hold a word. */
const SMALLEST = 44;
/** More areas than this say nothing to anybody. */
const MOST = 24;

export interface Mapped {
  /** `null` is everything smaller together. */
  tiles: { item: LargeItem | null; bytes: number; area: Area }[];
  /** What is too little even for one area together. */
  unseen: number;
}

/** As many items as get an area large enough, in a map of so many pixels. */
export function mapped({ items, totalBytes }: LargeFolders, width: number, height: number): Mapped {
  const large = items.filter(({ bytes }) => bytes > 0);
  const total = Math.max(
    totalBytes,
    large.reduce((sum, { bytes }) => sum + bytes, 0),
  );
  const pixel = total === 0 ? 0 : (width * height) / total;
  for (let shown = Math.min(large.length, MOST); shown > 0; shown -= 1) {
    const named = large.slice(0, shown);
    const rest = named.reduce((left, { bytes }) => left - bytes, total);
    const isSeen = rest * pixel >= SMALLEST * SMALLEST;
    const all: { item: LargeItem | null; bytes: number }[] = [
      ...named.map((item) => ({ item, bytes: item.bytes })),
      ...(isSeen ? [{ item: null, bytes: rest }] : []),
    ].sort((one, other) => other.bytes - one.bytes);
    const areas = treemap(
      all.map(({ bytes }) => bytes),
      width,
      height,
    );
    const tiles = all.flatMap((tile, at) => {
      const area = areas[at];
      return area ? [{ ...tile, area }] : [];
    });
    const fits = tiles.every(
      ({ item, area }) => item === null || Math.min(area.width, area.height) >= SMALLEST,
    );
    if (fits || shown === 1) return { tiles, unseen: isSeen ? 0 : rest };
  }
  return { tiles: [], unseen: total };
}
