// What is often left out: the patterns hit what they are meant for and nothing else, and ticking
// keeps what somebody typed.

import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Platform } from "./api";
import { hits } from "./exclude";
import {
  askedFor,
  groupsIn,
  isLeftOut,
  LEAVE_OUT,
  linesOf,
  patternsOf,
  RISKY,
  tick,
  USUAL,
  withUsual,
  type LeaveOut,
} from "./leaveOut";
import { EditJob, NewJob } from "./JobForm";
import { asked, clear, problem, sent, serveInvented, settle, show, shown } from "./testing";
import { text } from "./text";

afterEach(() => {
  vi.useRealTimers();
  clear();
});

const PLATFORMS: Platform[] = ["windows", "linux", "macos"];
const isHit = (group: LeaveOut, path: string, platform: Platform) =>
  patternsOf(group, platform).some((pattern) => hits(pattern, path, platform));

describe("the patterns", () => {
  it.each<[LeaveOut, Platform, string]>([
    ["temporary", "windows", "C:/Users/me/AppData/Local/Temp"],
    ["temporary", "windows", "C:/Windows/Temp"],
    ["temporary", "windows", "D:/Office/~$Letter.docx"],
    ["temporary", "linux", "/tmp/x"],
    ["temporary", "macos", "/Users/me/.DS_Store"],
    ["development", "linux", "/home/me/app/node_modules"],
    ["development", "windows", "D:/Code/app/target/debug"],
    ["development", "macos", "/Users/me/app/.venv"],
    ["browsers", "windows", "C:/Users/me/AppData/Local/Google/Chrome/User Data/Default/Cache"],
    ["browsers", "linux", "/home/me/.cache/mozilla"],
    ["browsers", "macos", "/Users/me/Library/Caches/Google/Chrome"],
    ["downloads", "windows", "C:/Users/me/Downloads/film.mkv.crdownload"],
    ["models", "linux", "/home/me/.ollama/models"],
    ["models", "windows", "D:/AI/flux.safetensors"],
    ["machines", "windows", "D:/VM/disk.vhdx"],
    ["machines", "macos", "/Users/me/Parallels/Windows.pvm"],
  ])("of %s hit on %s %s", (group, platform, path) => {
    expect(isHit(group, path, platform)).toBe(true);
  });

  it.each([
    "/home/me/Target",
    "/home/me/target/plan.docx",
    "/home/me/tmp/notes.txt",
    "/home/me/Cache/photo.jpg",
    "/home/me/Temp/letter.odt",
    "/home/me/build/house.pdf",
    "/home/me/Downloads/film.mkv",
    "/home/me/models/train.blend",
    "/home/me/.config/google-chrome/Default/Bookmarks",
    "/home/me/.config/google-chrome/Default/Login Data",
  ])("leave %s alone", (path) => {
    for (const platform of PLATFORMS)
      for (const group of LEAVE_OUT) expect(isHit(group, path, platform), group).toBe(false);
  });

  it("are none the server would refuse", () => {
    for (const platform of PLATFORMS)
      for (const group of LEAVE_OUT)
        for (const pattern of patternsOf(group, platform)) {
          expect(pattern).toBe(pattern.trim());
          expect(pattern).not.toMatch(/[\\\n]|\/$/);
        }
  });
});

describe("ticking a group", () => {
  it("adds what is missing and keeps every line of somebody", () => {
    const typed = "  D:/Mine \n*.tmp\n";
    const on = tick(typed, "temporary", true, "windows");
    expect(on.startsWith("  D:/Mine \n*.tmp\n")).toBe(true);
    expect(linesOf(on).filter((line) => line === "*.tmp").length).toBe(1);
    expect(isLeftOut(on, "temporary", "windows")).toBe(true);
    expect(linesOf(tick(on, "temporary", false, "windows"))).toEqual(["D:/Mine"]);
  });

  it("is on only while all of its patterns are there", () => {
    const on = tick("", "machines", true, "linux");
    expect(isLeftOut(on, "machines", "linux")).toBe(true);
    expect(isLeftOut(on.replace("*.vdi\n", ""), "machines", "linux")).toBe(false);
  });

  it("starts with what comes back by itself, never with what may be lost", () => {
    expect(groupsIn(withUsual("", "windows"), "windows")).toEqual(USUAL);
    for (const group of RISKY) expect(USUAL).not.toContain(group);
  });

  it("asks with every group, and without their patterns", () => {
    const { excludes, groups } = askedFor(withUsual("mine", "linux"), "linux");
    expect(excludes).toEqual(["mine"]);
    expect(groups.map(({ id }) => id)).toEqual([...LEAVE_OUT]);
  });
});

/** The clock goes on until the computer has been asked. */
async function wait(ms: number) {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
  await settle();
}
const box = (label: string) => {
  const found = [...document.querySelectorAll<HTMLLabelElement>("label.choice")].find((one) =>
    one.textContent.startsWith(label),
  );
  if (!(found?.control instanceof HTMLInputElement)) throw new Error(`no box ${label}`);
  return found.control;
};
const press = (input: HTMLElement) => {
  act(() => {
    input.click();
  });
};
const patterns = () => document.querySelector<HTMLTextAreaElement>("#excludes")?.value ?? "";
const measures = () => asked.filter(({ path }) => path.endsWith("/measure")).length;

describe("the form of a job", () => {
  it("says how much a new job takes, and what a group saves", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} />);
    await settle();
    expect(measures()).toBe(0);
    await wait(650);
    expect(measures()).toBe(1);
    const size = () => document.querySelector(".measured strong")?.textContent;
    const before = size();
    expect(before).toMatch(/\d/);
    expect(shown()).toContain(text("measure.without", { names: "" }).trim().slice(0, 4));
    expect(document.querySelectorAll(".saves").length).toBe(LEAVE_OUT.length);
    expect(shown()).toContain(text("leave.nothing"));
    // Ticking is arithmetic: the computer is not asked again.
    press(box(text("leave.models")));
    await wait(650);
    expect(size()).not.toBe(before);
    expect(measures()).toBe(1);
    expect(patterns()).toContain("*.safetensors");
    press(box(text("leave.temporary")));
    expect(patterns()).not.toContain("*.tmp");
  });

  it("waits for a button after a pattern was typed", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} />);
    await wait(650);
    const field = document.querySelector<HTMLTextAreaElement>("#excludes");
    act(() => {
      if (!field) return;
      Reflect.set(HTMLTextAreaElement.prototype, "value", `${field.value}\nD:/x`, field);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await wait(650);
    expect(measures()).toBe(1);
    expect(document.querySelector(".measured strong")).toBeNull();
    const again = [...document.querySelectorAll("button")].find(
      (one) => one.textContent === text("measure.again"),
    );
    if (!again) throw new Error("no button");
    press(again);
    await settle();
    expect(measures()).toBe(2);
    expect(document.querySelector(".measured strong")).not.toBeNull();
    expect(sent.at(-1)?.body).toMatchObject({ excludes: ["D:/x"] });
  });

  it("asks nothing for a job that is there until somebody wants to know", async () => {
    serveInvented();
    await show(<EditJob id={1} />);
    await wait(650);
    expect(measures()).toBe(0);
    expect(shown()).toContain(text("measure.start"));
    // What it leaves out is what it says, not what a new one would.
    expect(box(text("leave.development")).checked).toBe(false);
  });

  it("says at least when the time was not enough, and why it does not know", async () => {
    let answer = () =>
      Response.json({
        files: 1,
        bytes: 1000,
        unreadable: 3,
        partial: true,
        groups: [{ id: "models", files: 0, bytes: 0 }],
        bytes_per_second: null,
      });
    serveInvented({}, ({ path }) => (path.endsWith("/measure") ? answer() : undefined));
    await show(<NewJob deviceId={1} />);
    await wait(650);
    const least = text("measure.least", { files: 1, size: "" }).split(" ")[0] ?? "";
    expect(document.querySelector(".measured strong")?.textContent).toContain(least);
    expect(shown()).toContain(text("measure.unreadable", { count: 3 }));
    expect(shown()).toContain(text("leave.nothing.yet"));
    clear();
    answer = () => problem(504, "silent");
    await show(<NewJob deviceId={1} />);
    await wait(650);
    expect(document.querySelector('.measured [role="alert"]')?.textContent).toBe(
      text("error.silent"),
    );
    expect(shown()).toContain(text("measure.again"));
  });

  it("offers no size where the program cannot say it", async () => {
    serveInvented({}, ({ path, method }) => {
      if (path !== "/devices" || method !== "GET") return undefined;
      return Response.json([
        {
          id: 1,
          name: "Old",
          platform: "windows",
          os_version: "10",
          agent_version: "0.1.0",
          enrolled_at: 1,
          last_seen_at: 2,
          online: true,
        },
      ]);
    });
    await show(<NewJob deviceId={1} />);
    await wait(650);
    expect(measures()).toBe(0);
    expect(shown()).not.toContain(text("measure.start"));
    expect(document.querySelectorAll(".saves").length).toBe(0);
    expect(document.querySelectorAll(".leave-out .choice").length).toBe(LEAVE_OUT.length);
  });
});
