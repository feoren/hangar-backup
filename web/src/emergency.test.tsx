// The sheet for an emergency: what stands on it, and the recovery key only for whoever asks.

import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { App } from "./App";
import { asked, clear, click, problem, sent, serveInvented, settle, show, type } from "./testing";
import { text } from "./text";

const PASSWORD = "an invented password";

beforeEach(() => {
  history.replaceState(null, "", "/emergency");
  localStorage.clear();
  sessionStorage.clear();
});
afterEach(clear);

const sheet = () => document.querySelector(".sheet")?.textContent ?? "";
const key = () => document.querySelector(".sheet-key")?.textContent;
async function addKey() {
  await click(text("emergency.key.add"));
  const field = document.querySelector<HTMLInputElement>("dialog input[type=password]");
  if (!field) throw new Error("no password asked for");
  expect(document.querySelector("dialog")?.textContent).toContain(text("emergency.key.warning"));
  type(field, PASSWORD);
  act(() => {
    document.querySelector<HTMLElement>("dialog button[type=submit]")?.click();
  });
  await settle();
}

it("names the server, every computer with its jobs, and what to do", async () => {
  serveInvented({ disks: true });
  await show(<App />);
  for (const said of [location.origin, "0.2.0", "Office PC", "MacBook Air", "Family files"])
    expect(sheet()).toContain(said);
  for (const each of ["emergency.file", "emergency.computer", "emergency.lost"] as const)
    expect(sheet()).toContain(text(each));
  // Only a computer with the backup of a disk comes back from the stick.
  const button = `${text("nav.files")} > ${text("rescue.open")}`;
  expect(sheet()).toContain(text("emergency.computer.stick", { computers: "Office PC", button }));
  const guide = document.querySelector<HTMLAnchorElement>(".sheet-cases a");
  expect(guide?.getAttribute("href")).toMatch(
    /\/blob\/v0\.2\.0\/docs\/self-hosting\.md#restoring-the-server$/,
  );
  expect(asked.some(({ path }) => path === "/recovery-key")).toBe(false);
});

it("carries the fingerprint only when the server has a certificate of its own", async () => {
  serveInvented();
  await show(<App />);
  expect(sheet()).toMatch(/[0-9a-f]{64}/);
  clear();
  serveInvented({}, ({ path }) =>
    path === "/downloads"
      ? Response.json({ targets: [], pin: null, fingerprint: null })
      : undefined,
  );
  await show(<App />);
  expect(sheet()).toContain(location.origin);
  expect(sheet()).not.toContain(text("emergency.fingerprint"));
});

it("promises no boot stick where no disk is backed up", async () => {
  serveInvented();
  await show(<App />);
  expect(sheet()).not.toContain(text("rescue.open"));
  const button = `${text("nav.settings")} > ${text("move")}`;
  expect(sheet()).toContain(text("emergency.computer.new", { button }));
});

it("shows the recovery key only after the password, and keeps it nowhere", async () => {
  serveInvented();
  await show(<App />);
  expect(key()).toBeUndefined();
  expect(sheet()).toContain(text("emergency.key.where"));
  await addKey();
  expect(sent.map(({ path, body }) => [path, body])).toEqual([
    ["/recovery-key", { password: PASSWORD }],
  ]);
  const shownKey = key() ?? "";
  expect(shownKey).not.toBe("");
  expect(sheet()).toContain(text("emergency.key.on"));
  const kept = [localStorage, sessionStorage].flatMap((storage) =>
    Array.from({ length: storage.length }, (_, at) => storage.getItem(storage.key(at) ?? "")),
  );
  const stored = [...kept, location.href].join(" ");
  expect(stored).not.toContain(shownKey);
  await click(text("emergency.key.remove"));
  expect(key()).toBeUndefined();
  // Whoever comes back is asked again.
  await addKey();
  await click(text("nav.overview"));
  act(() => {
    history.back();
  });
  await settle();
  expect(key()).toBeUndefined();
});

it("shows no key with a wrong password", async () => {
  serveInvented({}, ({ path }) =>
    path === "/recovery-key" ? problem(403, "credentials") : undefined,
  );
  await show(<App />);
  await addKey();
  expect(key()).toBeUndefined();
  expect(document.querySelector("dialog")).not.toBeNull();
});

it("prints the notes, and prints when asked", async () => {
  serveInvented();
  const print = vi.fn();
  vi.stubGlobal("print", print);
  await show(<App />);
  const notes = document.querySelector<HTMLTextAreaElement>(".sheet textarea");
  act(() => {
    Reflect.set(HTMLTextAreaElement.prototype, "value", "In the cellar", notes);
    notes?.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(document.querySelector(".sheet-notes")?.textContent).toBe("In the cellar");
  await click(text("emergency.print"));
  expect(print).toHaveBeenCalledOnce();
});
