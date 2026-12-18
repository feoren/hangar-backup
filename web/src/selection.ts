// What is chosen in a backup for restoring. A chosen folder holds everything in it, so nothing
// below it is chosen on its own.

import type { SnapshotEntry } from "./api";
import { isBelow } from "./paths";

export type Picked = Pick<SnapshotEntry, "path" | "type" | "size">;

/** In a chosen folder. */
export const isCovered = (chosen: readonly Picked[], path: string) =>
  chosen.some((other) => isBelow(path, other.path));

export const isChosen = (chosen: readonly Picked[], path: string) =>
  chosen.some((other) => other.path === path);

export function toggle(chosen: readonly Picked[], entry: Picked): Picked[] {
  if (isCovered(chosen, entry.path)) return [...chosen];
  return isChosen(chosen, entry.path)
    ? chosen.filter((other) => other.path !== entry.path)
    : [...chosen.filter((other) => !isBelow(other.path, entry.path)), pick(entry)];
}

/** Every entry that is not chosen yet, of one folder. */
export function chooseAll(chosen: readonly Picked[], entries: readonly Picked[]): Picked[] {
  return entries.reduce<Picked[]>(
    (all, entry) =>
      isChosen(all, entry.path) || isCovered(all, entry.path) ? all : toggle(all, entry),
    [...chosen],
  );
}

export function dropAll(chosen: readonly Picked[], entries: readonly Picked[]): Picked[] {
  return chosen.filter((other) => !entries.some((entry) => entry.path === other.path));
}

export interface Summary {
  files: number;
  folders: number;
  /** Of the files; what a folder holds is not known before it is restored. */
  bytes: number;
}

export function summary(chosen: readonly Picked[]): Summary {
  return chosen.reduce<Summary>(
    (sum, { type, size }) =>
      type === "directory"
        ? { ...sum, folders: sum.folders + 1 }
        : { ...sum, files: sum.files + 1, bytes: sum.bytes + (size ?? 0) },
    { files: 0, folders: 0, bytes: 0 },
  );
}

const pick = ({ path, type, size }: Picked): Picked => ({ path, type, size });
