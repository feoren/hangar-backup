// What many people do not need in a backup, in groups to tick. A group is nothing but patterns in
// the text of the job: it is on when all of them are there, and what somebody typed stays.
//
// The rules of a pattern are those of `exclude.ts`. A name that people also give to their own
// folders, such as "target" or "Cache", is only meant below what makes it one.

import type { Platform } from "./api";
import type { PatternGroup } from "./wire";

export const LEAVE_OUT = [
  "temporary",
  "development",
  "browsers",
  "downloads",
  "models",
  "machines",
] as const;
export type LeaveOut = (typeof LEAVE_OUT)[number];

/** They take much room and can hold what is nowhere else: nobody loses them without choosing to. */
export const RISKY: readonly LeaveOut[] = ["models", "machines"];
/** What comes back by itself: a new job leaves it out until somebody unticks it. */
export const USUAL: readonly LeaveOut[] = LEAVE_OUT.filter((group) => !RISKY.includes(group));

type Patterns = { all: readonly string[] } & Partial<Record<Platform, readonly string[]>>;

const PATTERNS: Record<LeaveOut, Patterns> = {
  temporary: {
    all: ["*.tmp", "~$*"],
    windows: ["**/AppData/Local/Temp", "?:/Windows/Temp"],
    linux: ["/tmp/**", "/var/tmp/**", "**/.cache/thumbnails"],
    macos: ["/private/tmp/**", "/private/var/folders/**", ".DS_Store"],
  },
  development: {
    all: [
      "node_modules",
      "__pycache__",
      ".venv",
      ".tox",
      ".mypy_cache",
      ".pytest_cache",
      ".gradle",
      ".next",
      "**/target/debug",
      "**/target/release",
      "**/target/classes",
    ],
  },
  browsers: {
    all: ["**/Firefox/Profiles/*/cache2"],
    windows: [
      "**/User Data/*/Cache",
      "**/User Data/*/Code Cache",
      "**/User Data/*/GPUCache",
      "**/User Data/*/Service Worker/CacheStorage",
    ],
    linux: [
      "**/.cache/google-chrome",
      "**/.cache/chromium",
      "**/.cache/microsoft-edge",
      "**/.cache/BraveSoftware",
      "**/.cache/mozilla",
    ],
    macos: [
      "**/Library/Caches/Google/Chrome",
      "**/Library/Caches/Microsoft Edge",
      "**/Library/Caches/BraveSoftware",
      "**/Library/Caches/Firefox",
      "**/Library/Caches/com.apple.Safari",
    ],
  },
  downloads: {
    all: ["*.crdownload", "*.part", "*.partial", "*.opdownload", "*.aria2"],
    macos: ["*.download"],
  },
  models: {
    all: [
      "*.safetensors",
      "*.gguf",
      "*.ckpt",
      "**/.ollama/models",
      "**/.lmstudio/models",
      "**/.cache/huggingface",
    ],
  },
  machines: {
    all: ["*.vhdx", "*.vhd", "*.vmdk", "*.vdi", "*.qcow2"],
    macos: ["*.utm", "*.pvm", "*.vmwarevm"],
  },
};

export const patternsOf = (group: LeaveOut, platform: Platform): string[] => [
  ...PATTERNS[group].all,
  ...(PATTERNS[group][platform] ?? []),
];

/** The lines somebody typed, as the server gets them. */
export const linesOf = (typed: string) =>
  typed
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

/** Whether all of a group is left out. */
export function isLeftOut(typed: string, group: LeaveOut, platform: Platform): boolean {
  const lines = new Set(linesOf(typed));
  return patternsOf(group, platform).every((pattern) => lines.has(pattern));
}

export const groupsIn = (typed: string, platform: Platform) =>
  LEAVE_OUT.filter((group) => isLeftOut(typed, group, platform));

/** The text with the patterns of a group, or without them; every other line stays as it is. */
export function tick(typed: string, group: LeaveOut, on: boolean, platform: Platform): string {
  const patterns = patternsOf(group, platform);
  if (!on) {
    return typed
      .split("\n")
      .filter((line) => !patterns.includes(line.trim()))
      .join("\n");
  }
  const lines = new Set(linesOf(typed));
  const missing = patterns.filter((pattern) => !lines.has(pattern));
  const before = typed.replace(/\n+$/, "");
  return [...(before === "" ? [] : [before]), ...missing].join("\n");
}

/** With what a new job leaves out. */
export const withUsual = (typed: string, platform: Platform) =>
  USUAL.reduce((lines, group) => tick(lines, group, true, platform), typed);

/** How the device is asked: with every group still in it, so it says for each what it saves. */
export function askedFor(typed: string, platform: Platform) {
  const out = groupsIn(typed, platform).flatMap((group) => patternsOf(group, platform));
  return {
    excludes: linesOf(typed).filter((line) => !out.includes(line)),
    groups: LEAVE_OUT.map((id): PatternGroup => ({ id, patterns: patternsOf(id, platform) })),
  };
}
