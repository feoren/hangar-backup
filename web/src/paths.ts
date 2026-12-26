// Paths as the protocol writes them: `C:/Users/me`, `//nas/share/x`, `/home/me`.

import type { Platform } from "./api";

/** Signs that turn a name around, hide a part of it or break its line. The same as `misleads` in
 * `server/src/archive.rs`: what joins letters or chooses the look of a sign belongs to usual names,
 * Persian ones and many with an emoji. */
const MISLEADING =
  /[\p{Cc}\u00ad\u061c\u115f\u1160\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\u2800\u3164\ufeff\uffa0\ufff0-\ufffb]|\u034f|\u17b4|\u17b5|[\u{e0000}-\u{e001f}\u{e0080}-\u{e00ff}\u{e01f0}-\u{e0fff}]/gu;

/** With a mark in the place of each sign that could make a program look like a picture. */
export const plain = (said: string) => said.replace(MISLEADING, "\ufffd");

/** The same for what a system or a program said, which may have several lines. */
export const plainLines = (said: string) =>
  said.replaceAll("\t", " ").split(/\r?\n/).map(plain).join("\n");

/** How the device's owner knows the path. */
export function shownPath(path: string, platform: Platform): string {
  if (platform !== "windows") return plain(path);
  const shown = plain(path).replaceAll("/", "\\");
  return /^[A-Za-z]:$/.test(shown) ? `${shown}\\` : shown;
}

/** What somebody typed, in the form of the protocol. */
export function typedPath(typed: string, platform: Platform): string {
  const path = platform === "windows" ? typed.trim().replaceAll("\\", "/") : typed.trim();
  return path.length > 1 ? path.replace(/\/+$/, "") || "/" : path;
}

/** A folder below another one as somebody typed it; `null` when it would lead out of it. */
export function pathBelow(folder: string, typed: string, platform: Platform): string | null {
  const parts = typedPath(typed, platform)
    .split("/")
    .filter((part) => part !== "");
  if (parts.some((part) => /^\.+$/.test(part) || (platform === "windows" && part.includes(":")))) {
    return null;
  }
  return parts.length === 0 ? folder : `${folder.replace(/\/$/, "")}/${parts.join("/")}`;
}

/** The folder a path is in; `null` for a drive, a share or `/`. */
export function parentOf(path: string): string | null {
  const root = /^(\/\/[^/]+\/[^/]+|[A-Za-z]:|\/)/.exec(path)?.[0] ?? "";
  if (path.length <= root.length) return null;
  const parent = path.slice(0, path.lastIndexOf("/"));
  return parent.length < root.length ? root : parent;
}

/** The folders on the way to a path, from the outermost one, the path itself last. */
export function wayTo(path: string): string[] {
  const way = [path];
  for (let parent = parentOf(path); parent !== null; parent = parentOf(parent)) way.unshift(parent);
  return way;
}

export const lastName = (path: string) =>
  parentOf(path) === null ? path : path.slice(path.lastIndexOf("/") + 1);

export const isBelow = (path: string, folder: string) =>
  path !== folder && path.startsWith(folder === "/" ? "/" : `${folder}/`);

/** The folder a found entry lies in, to go there; above what the backup starts with, its start. */
export function placeOf(path: string, tops: string[]): { folder: string | null; shown: string } {
  const parent = parentOf(path);
  const top = parent === null ? undefined : tops.find((t) => parent === t || isBelow(parent, t));
  if (parent === null || top === undefined) return { folder: null, shown: parent ?? path };
  // From the folder the backup starts with: what is above it only makes the line long. Two of the
  // same name are told apart by their whole path.
  const above = parentOf(top);
  const alone = tops.filter((other) => lastName(other) === lastName(top)).length === 1;
  const shown = above !== null && alone ? parent.slice(top.length - lastName(top).length) : parent;
  return { folder: parent, shown };
}
