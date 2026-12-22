// Images (ADR 0005): the names of their sources and targets, and what the server says about them.
// A source or a target is named in the form of the device it is on, as typed: the server never
// takes it apart, so the interface does not turn its slashes either.

import type { ErrorCode, Platform } from "./api";
import type { MessageKey } from "./i18n";

/** As long as the server takes (`MAX_PATH_BYTES`). */
const MOST_BYTES = 32 * 1024;

/** Examples for the hints, in the form of each system. */
export const IMAGE_EXAMPLES: Record<Platform, string> = {
  windows: "D:\\Images\\disk.img",
  linux: "/srv/images/disk.img",
  macos: "/Users/Shared/disk.img",
};

/**
 * Whether a source or target is a whole path on a device of this system: `D:\x`, `\\server\x` or
 * `\\.\PhysicalDrive1` on Windows, `/x` elsewhere. A relative one would lead wherever the agent
 * runs. The server checks the same and less (`validate_image_path`).
 */
export function isImagePath(path: string, platform: Platform): boolean {
  const absolute =
    platform === "windows" ? /^([A-Za-z]:[\\/]|[\\/]{2})./.test(path) : /^\/./.test(path);
  // Control characters, which the server refuses as well (`char::is_control`).
  const plain = !/\p{Cc}/u.test(path);
  return absolute && plain && new TextEncoder().encode(path).length <= MOST_BYTES;
}

/**
 * Whether a path names a device rather than a file, as the agent tells them (`is_device_path` in
 * `agent/src/image.rs`): `\\.\PhysicalDrive1`, `\\?\C:`, `\\?\Volume{...}` and everything below
 * `/dev/`. The interface takes only files for now: the agent refuses a device as a target, and
 * reading one has not been tested on a real device (ADR 0005).
 */
export function isDevicePath(path: string): boolean {
  const slashes = path.replaceAll("\\", "/");
  if (slashes.startsWith("//./")) return true;
  if (slashes.startsWith("//?/")) {
    const rest = slashes.slice(4);
    // `\\?\C:\file` is a path and `\\?\UNC\...` a share; `\\?\C:` alone is the volume itself.
    const drive = /^[A-Za-z]:\//.test(rest);
    const share = rest.slice(0, 4).toLowerCase() === "unc/";
    return !drive && !share;
  }
  const names = slashes.split("/").filter((name) => name !== "" && name !== ".");
  return slashes.startsWith("/") && names[0] === "dev" && names.length > 1;
}

/** The last name of a source, for the name of its job: `disk.img`, `PhysicalDrive1`, `sdb`. */
export function imageName(path: string): string {
  const names = path.split(/[\\/]/).filter((name) => name !== "" && name !== "." && name !== "?");
  return names.at(-1) ?? "";
}

/** What an error means where an image is made or written back; the general text otherwise. */
export function imageError(error: ErrorCode): MessageKey {
  switch (error) {
    case "unsupported":
      return "image.error.unsupported";
    case "target":
      return "image.error.target";
    case "job":
      return "image.error.job";
    default:
      return `error.${error}`;
  }
}
