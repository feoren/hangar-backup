// Whole disks: what a computer says about them, files out of the image of one, and the boot stick
// (ADR 0005, crates/hangar-backup-protocol/src/disk.rs). Names are the server's.

import {
  diskId,
  get,
  getPatiently,
  nothing,
  query,
  send,
  withIdentity,
  type Identity,
  type Device,
  type DiskId,
  type ErrorCode,
} from "./api";
import { flag, list, number, object, oneOf, optional, text } from "./check";
import type { MessageKey } from "./i18n";
import * as wire from "./wire";

const REFUSALS = wire.DiskRefusal;
/** Why a disk cannot be backed up or written. */
export type DiskRefusal = (typeof REFUSALS)[number];

export interface DiskPartition {
  number: number;
  bytes: number;
  fileSystem: string | null;
  /** Drive letters or mount points. */
  mounts: string[];
}

export interface Disk {
  path: string;
  model: string;
  id: DiskId;
  removable: boolean;
  /** Holds the running system. */
  system: boolean;
  partitions: DiskPartition[];
  noBackup: DiskRefusal | null;
  noRestore: DiskRefusal | null;
}

const diskPartition = object<wire.DiskPartition, DiskPartition>((value) => ({
  number: value("number", number),
  bytes: value("bytes", number),
  fileSystem: value("file_system", optional(text)),
  mounts: value("mounts", list(text)),
}));

const disk = object<wire.DiskInfo, Disk>((value) => ({
  path: value("path", text),
  model: value("model", text),
  id: value("id", diskId),
  removable: value("removable", flag),
  system: value("system", flag),
  partitions: value("partitions", list(diskPartition)),
  noBackup: value("no_backup", optional(oneOf(REFUSALS))),
  noRestore: value("no_restore", optional(oneOf(REFUSALS))),
}));

/** Asks the computer itself, so it has to be there. */
export const fetchDisks = (device: number) =>
  send(
    "POST",
    `/devices/${String(device)}/disks`,
    {},
    object<wire.DiskList, Disk[]>((value) => value("disks", list(disk))),
  );

export const isSameDisk = (one: DiskId, other: DiskId) =>
  one.serial === other.serial && one.bytes === other.bytes;

/** Whether whole disks are a thing on this system at all (never on macOS). */
export const knowsDisks = ({ platform }: Device) => platform !== "macos";

/** Whether an image can be written to a disk of this computer. */
export const canWriteDisks = (device: Device) =>
  knowsDisks(device) && device.canDisks && !device.detached;

/** What an error means where a whole disk is backed up or written; the general text otherwise. */
export function diskError(error: ErrorCode): MessageKey {
  switch (error) {
    case "unsupported":
      return "disk.needs_update";
    case "target":
      return "disk.error.target";
    case "in_use":
      return "disk.error.in_use";
    default:
      return `error.${error}`;
  }
}

// The words that confirm a disk before it is overwritten

/** Of a serial number, enough to look at and short enough to type. */
const TAIL_CHARS = 4;

const bare = (typed: string) => typed.replace(/\s/g, "").toLowerCase();
const serialOf = ({ id }: Disk) => id.serial.trim();

/** What names one disk among all of its computer: its model, and the end of its serial number. */
export interface DiskWords {
  /** `null` when another disk has the same one, or this one has none. */
  model: string | null;
  serial: string;
}

/** The words to type for a disk; each of them fits no other disk of the list. */
export function wordsFor(chosen: Disk, all: Disk[]): DiskWords {
  const others = all.filter((other) => !isSameDisk(other.id, chosen.id));
  const model = chosen.model.trim();
  const isOwn = model !== "" && others.every((other) => bare(other.model) !== bare(model));
  const serial = serialOf(chosen);
  const tail = serial.slice(-TAIL_CHARS);
  const isClear =
    bare(tail).length === TAIL_CHARS &&
    others.every((other) => !bare(serialOf(other)).endsWith(bare(tail)));
  return { model: isOwn ? model : null, serial: isClear ? tail : serial };
}

/** Whether what was typed names the disk. How it is spaced and written, large or small, is free. */
export function confirms(typed: string, words: DiskWords): boolean {
  const said = bare(typed);
  return (
    said !== "" &&
    (said === bare(words.serial) || (words.model !== null && said === bare(words.model)))
  );
}

// Files out of an image

export interface ImagePartition {
  number: number;
  bytes: number;
  fileSystem: string | null;
  label: string | null;
  /** Whether files can be taken out of it. */
  readable: boolean;
}

export const fetchImagePartitions = (snapshot: number) =>
  get(
    `/snapshots/${String(snapshot)}/image/partitions`,
    object<wire.ImagePartitions, ImagePartition[]>((value) =>
      value(
        "partitions",
        list(
          object<wire.ImagePartition, ImagePartition>((part) => ({
            number: part("number", number),
            bytes: part("bytes", number),
            fileSystem: part("file_system", optional(text)),
            label: part("label", optional(text)),
            readable: part("readable", flag),
          })),
        ),
      ),
    ),
  );

export const UNREADABLE = wire.ImageUnreadable;

export interface ImageEntry {
  name: string;
  kind: wire.ImageEntryKind;
  size: number | null;
  modifiedMs: number | null;
  /** Why it cannot be opened or loaded; the image itself holds it all the same. */
  unreadable: (typeof UNREADABLE)[number] | null;
}

export interface ImageFolder {
  entries: ImageEntry[];
  /** Where it goes on. */
  next: string | null;
}

/** Where something lies in an image: its partition and the names down to it, joined with `/`.
 * Without a path it is the top of the partition. */
export interface ImagePlace {
  partition: number;
  path: string | null;
}

/** A folder of a partition: folders first, a part of them at a time. */
export const fetchImageFolder = (
  snapshot: number,
  { partition, path }: ImagePlace,
  cursor: string | null,
) =>
  getPatiently(
    `/snapshots/${String(snapshot)}/image/entries${query({ partition, path, cursor })}`,
    object<wire.ImageEntries, ImageFolder>((value) => ({
      entries: value(
        "entries",
        list(
          object<wire.ImageEntry, ImageEntry>((entry) => ({
            name: entry("name", text),
            kind: entry("kind", oneOf(wire.ImageEntryKind)),
            size: entry("size", optional(number)),
            modifiedMs: entry("modified_ms", optional(number)),
            unreadable: entry("unreadable", optional(oneOf(UNREADABLE))),
          })),
        ),
      ),
      next: value("next", optional(text)),
    })),
  );

export const imageFileAddress = (snapshot: number, { partition, path }: ImagePlace) =>
  `/api/v1/snapshots/${String(snapshot)}/image/file${query({ partition, path })}`;

/** A folder, or the whole partition, as a ZIP with the times of this clock. */
export const imageZipAddress = (snapshot: number, { partition, path }: ImagePlace) =>
  `/api/v1/snapshots/${String(snapshot)}/image/zip${query({ partition, path, offset_minutes: -new Date().getTimezoneOffset() })}`;

// Boot stick

export interface RescueCode {
  /** Eight groups of four, joined with dashes. */
  code: string;
  expiresMs: number;
}

/** A code for the stick; it ends whatever an earlier one opened. */
export const createRescueCode = (device: number, identity: Identity) =>
  send(
    "POST",
    `/devices/${String(device)}/rescue`,
    withIdentity(identity),
    object<wire.RescueCode, RescueCode>((value) => ({
      code: value("code", text),
      expiresMs: value("expires_ms", number),
    })),
  );

export const endRescue = (device: number) =>
  send("DELETE", `/devices/${String(device)}/rescue`, {}, nothing);

export const REPOSITORY = "https://github.com/feoren/hangar-backup";
/** A newer program opens what an older server made. */
export const LATEST_RELEASE = `${REPOSITORY}/releases/latest`;
export const RESCUE_FILE = "hangar-backup-rescue-amd64.iso";

/** The stick belongs to the version of the server, so it comes from that release and no other. */
export const rescueRelease = (version: string) => `${REPOSITORY}/releases/tag/v${version}`;

/** What to do when the server itself is lost. */
export const serverGuide = (version: string) =>
  `${REPOSITORY}/blob/v${version}/docs/self-hosting.md#restoring-the-server`;

export const rescueGuide = (version: string) =>
  `${REPOSITORY}/blob/v${version}/docs/rescue-stick.md`;
