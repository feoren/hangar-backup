// Areas as large as the values they stand for, as close to squares as they get ("squarified
// treemaps", Bruls, Huizing and van Wijk, 2000).

export interface Area {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** One area for every value, in their order, which has to be the largest first. Together they fill
 * `width` times `height`. A value of zero or less gets an empty one. */
export function treemap(values: number[], width: number, height: number): Area[] {
  const sizes = values.map((value) => (Number.isFinite(value) ? Math.max(0, value) : 0));
  const total = sizes.reduce((sum, size) => sum + size, 0);
  const areas: Area[] = sizes.map(() => ({ left: 0, top: 0, width: 0, height: 0 }));
  if (total === 0 || width <= 0 || height <= 0) return areas;
  const scale = (width * height) / total;
  const free = { left: 0, top: 0, width, height };
  let at = 0;
  while (at < sizes.length) {
    // A row along the shorter side, as long as one more makes its areas squarer.
    const side = Math.min(free.width, free.height);
    let [end, sum, worst] = [at, 0, Infinity];
    while (end < sizes.length) {
      const size = (sizes[end] ?? 0) * scale;
      const next = sum + size;
      const ratio = worstOf((sizes[at] ?? 0) * scale, size, next, side);
      if (end > at && ratio > worst) break;
      [end, sum, worst] = [end + 1, next, ratio];
    }
    const depth = side === 0 ? 0 : sum / side;
    const across = free.width < free.height;
    let along = 0;
    for (; at < end; at += 1) {
      const length = depth === 0 ? 0 : ((sizes[at] ?? 0) * scale) / depth;
      areas[at] = across
        ? { left: free.left + along, top: free.top, width: length, height: depth }
        : { left: free.left, top: free.top + along, width: depth, height: length };
      along += length;
    }
    if (across) {
      free.top += depth;
      free.height = Math.max(0, free.height - depth);
    } else {
      free.left += depth;
      free.width = Math.max(0, free.width - depth);
    }
  }
  return areas;
}

/** How far the longest and the shortest area of a row are from a square. */
function worstOf(largest: number, smallest: number, sum: number, side: number): number {
  if (smallest <= 0 || sum <= 0) return Infinity;
  const [square, whole] = [side * side, sum * sum];
  return Math.max((square * largest) / whole, whole / (square * smallest));
}
