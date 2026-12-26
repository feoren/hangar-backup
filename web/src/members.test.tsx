// Several users: the invite, the admin's list, the activity, and what a member sees and asks for.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ActivityPage } from "./ActivityPage";
import { App } from "./App";
import { DevicePage } from "./DevicePage";
import { en } from "./i18n/en";
import { forgetJoinCode, joinAddress } from "./join";
import { Members } from "./Members";
import { DEEDS } from "./people";
import { rightsOf } from "./rights";
import {
  asked,
  clear,
  click,
  problem,
  sent,
  serveInvented,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";

const PASSWORD = "correct horse battery";

beforeEach(() => {
  history.replaceState(null, "", "/");
  localStorage.clear();
});
afterEach(() => {
  act(forgetJoinCode);
  clear();
});

const byId = (id: string): HTMLInputElement => {
  const found = document.getElementById(id);
  if (!(found instanceof HTMLInputElement)) throw new Error(`no field ${id}`);
  return found;
};
const dialog = () => {
  const open = document.querySelector("dialog");
  if (!open) throw new Error("no dialog");
  return open;
};
async function press(element: HTMLElement | null | undefined) {
  if (!element) throw new Error("nothing to press");
  act(() => {
    element.click();
  });
  await settle();
}
/** Shows who the admin is, in the dialog in front. */
async function identify(action: string) {
  const front = [...document.querySelectorAll("dialog")].at(-1);
  const password = front?.querySelector<HTMLInputElement>("input[type=password]");
  if (!front || !password) throw new Error("no password asked for");
  type(password, PASSWORD);
  await press([...front.querySelectorAll("button")].find((one) => one.textContent === action));
}
/** The button of the open dialog, as the page behind it may have one of the same name. */
const answer = (label: string) =>
  press([...dialog().querySelectorAll("button")].find((button) => button.textContent === label));
async function submit() {
  act(() => {
    document.querySelector("form")?.requestSubmit();
  });
  await settle();
}
async function go(address: string) {
  act(() => {
    history.pushState(null, "", address);
    window.dispatchEvent(new PopStateEvent("popstate"));
  });
  await settle();
  await settle();
}
const sentTo = () => sent.map(({ method, path }) => `${method} ${path}`);
const refused = () => asked.filter(({ status }) => status === 403);

describe("signing in", () => {
  it("asks for a name only where there are members", async () => {
    serveInvented();
    await show(<App />);
    await click(text("logout"));
    expect(document.getElementById("password")).not.toBeNull();
    expect(document.getElementById("name")).toBeNull();
  });

  it("lets a member in by name and the admin without one", async () => {
    serveInvented({ members: true });
    await show(<App />);
    await click(text("logout"));
    expect(shown()).toContain(text("login.name.hint"));
    type(byId("password"), PASSWORD);
    await submit();
    expect(sent.at(-1)?.body).toEqual({ password: PASSWORD });
    await click(text("logout"));
    type(byId("name"), "Mara");
    type(byId("password"), PASSWORD);
    await submit();
    expect(sent.at(-1)?.body).toEqual({ name: "Mara", password: PASSWORD });
    expect(shown()).toContain("Family laptop");
    expect(shown()).not.toContain("MacBook Air");
  });

  it("does not say whether the name or the password was wrong", async () => {
    serveInvented({ members: true });
    await show(<App />);
    await click(text("logout"));
    for (const name of ["Nobody", "Studio help"]) {
      type(byId("name"), name);
      type(byId("password"), PASSWORD);
      await submit();
      expect(document.getElementById("form-error")?.textContent).toBe(text("login.wrong"));
    }
  });
});

describe("the invite", () => {
  /** Makes one as the admin does, and signs out. */
  async function invited(): Promise<string> {
    const answered = await fetch("/api/v1/members/2/invite", {
      method: "POST",
      body: JSON.stringify({ password: PASSWORD }),
    });
    const body: unknown = await answered.json();
    const code: unknown = typeof body === "object" && body ? Reflect.get(body, "code") : null;
    if (typeof code !== "string") throw new Error("no code");
    await fetch("/api/v1/logout", { method: "POST" });
    return code;
  }

  it("takes the code out of the address, sets the password and signs in", async () => {
    serveInvented({ members: true });
    const code = await invited();
    const store = vi.spyOn(Storage.prototype, "setItem");
    history.replaceState(null, "", new URL(joinAddress(code)));
    expect(location.hash).toBe(`#join=${code}`);
    await show(<App />);
    expect(location.href).not.toContain(code);
    expect(document.body.innerHTML).not.toContain(code);
    expect(shown()).toContain(text("join.title"));
    type(byId("password"), "short");
    type(byId("repeated"), "short");
    await submit();
    expect(shown()).toContain(text("password.short"));
    type(byId("password"), PASSWORD);
    type(byId("repeated"), PASSWORD);
    await submit();
    expect(sent.at(-1)).toMatchObject({ path: "/join", body: { code, password: PASSWORD } });
    expect(shown()).toContain("MacBook Air");
    expect(shown()).not.toContain("Office PC");
    expect(store.mock.calls.flat().join()).not.toContain(code);
    store.mockRestore();
  });

  it("says when it is over and leads to the sign-in", async () => {
    serveInvented({ members: true });
    await fetch("/api/v1/logout", { method: "POST" });
    history.replaceState(null, "", "/#join=long-gone");
    await show(<App />);
    type(byId("password"), PASSWORD);
    type(byId("repeated"), PASSWORD);
    await submit();
    expect(document.querySelector("h2")?.textContent).toBe(text("join.over"));
    expect(document.querySelector("[role=alert]")?.textContent).toBe(text("join.over.text"));
    await click(text("join.sign_in"));
    expect(document.getElementById("name")).not.toBeNull();
  });

  it("can be put aside where somebody is signed in", async () => {
    serveInvented({ members: true });
    history.replaceState(null, "", "/#join=some-code");
    await show(<App />);
    expect(shown()).toContain(text("join.signed_in"));
    await click(text("join.leave"));
    expect(shown()).toContain("Office PC");
  });
});

describe("the list of the admin", () => {
  const row = (name: string) => {
    const found = [...document.querySelectorAll<HTMLElement>(".members > li")].find(
      (one) => one.querySelector("strong")?.textContent === name,
    );
    if (!found) throw new Error(`no member ${name}`);
    return found;
  };
  async function choose(name: string, item: string) {
    await press(
      [...document.querySelectorAll<HTMLElement>("button")].find(
        (one) => one.textContent === item && one.closest("li") === row(name),
      ),
    );
  }

  it("shows state, computers and the last time", async () => {
    serveInvented({ members: true });
    await show(<Members />);
    expect(row("Mara").textContent).toContain("Office PC, Family laptop");
    expect(row("Studio help").textContent).toContain(text("members.locked"));
    expect(row("Studio help").textContent).toContain(text("members.no_devices"));
    expect(row("Studio help").textContent).toContain(text("members.factor"));
    expect(row("Jonas").textContent).toContain(text("members.invited", { when: "" }).trim());
  });

  it("adds somebody and shows the link this one time", async () => {
    serveInvented({ members: true });
    await show(<Members />);
    await click(text("members.add"));
    const name = dialog().querySelector<HTMLInputElement>("input:not([type=checkbox])");
    if (!name) throw new Error("no name");
    type(name, " Mara ");
    await answer(text("members.invite.make"));
    expect(dialog().textContent).toContain(text("members.error.name"));
    type(name, "Ida");
    await press(dialog().querySelector<HTMLElement>("input[type=checkbox]"));
    await answer(text("members.invite.make"));
    expect(sent.at(-1)?.body).toEqual({ name: "Ida", devices: [1] });
    await identify(text("factor.confirm"));
    expect(sent.at(-1)?.body).toEqual({ name: "Ida", devices: [1], password: PASSWORD });
    const link = dialog().querySelector("pre")?.textContent;
    expect(link).toMatch(/\/#join=.+/);
    expect(dialog().textContent).toContain(text("members.link.text", { name: "Ida" }));
    await answer(text("close"));
    expect(document.body.innerHTML).not.toContain("#join=");
    expect(row("Ida").textContent).toContain("Office PC");
  });

  it("changes what is shared", async () => {
    serveInvented({ members: true });
    await show(<Members />);
    await choose("Mara", text("edit"));
    await press(dialog().querySelector<HTMLElement>("input[type=checkbox]"));
    await answer(text("save"));
    expect(sent.at(-1)).toMatchObject({
      method: "PUT",
      path: "/members/1",
      body: { name: "Mara", devices: [2] },
    });
    expect(row("Mara").textContent).not.toContain("Office PC");
  });

  it("says what happens before it locks, resets or removes", async () => {
    serveInvented({ members: true });
    await show(<Members />);
    await choose("Mara", text("members.lock"));
    expect(dialog().textContent).toContain(text("members.lock.text"));
    expect(sent).toEqual([]);
    await answer(text("members.lock"));
    expect(row("Mara").textContent).toContain(text("members.locked"));
    await choose("Mara", text("members.unlock"));
    expect(dialog().textContent).toContain(text("members.unlock.text"));
    await identify(text("members.unlock"));
    expect(sent.at(-1)?.body).toEqual({ locked: false, password: PASSWORD });
    expect(row("Mara").textContent).not.toContain(text("members.locked"));
    await choose("Mara", text("members.invite"));
    expect(dialog().textContent).toContain(text("members.invite.text"));
    await identify(text("members.invite.make"));
    expect(sent.at(-1)?.body).toEqual({ password: PASSWORD });
    expect(dialog().querySelector("pre")?.textContent).toContain("#join=");
    await answer(text("close"));
    await choose("Studio help", text("members.factor.end"));
    expect(dialog().textContent).toContain(text("members.factor.text"));
    await identify(text("switch_off"));
    expect(sent.at(-1)?.body).toEqual({ password: PASSWORD });
    expect(row("Studio help").textContent).not.toContain(text("members.factor"));
    await choose("Mara", text("remove"));
    expect(dialog().textContent).toContain(text("members.remove.text"));
    await answer(text("remove"));
    expect(shown()).not.toContain("Mara");
    expect(sentTo()).toEqual([
      "PUT /members/1/locked",
      "PUT /members/1/locked",
      "POST /members/1/invite",
      "POST /members/3/second-factor/disable",
      "DELETE /members/1",
    ]);
  });
});

it("shows the activity and loads older entries, none twice", async () => {
  serveInvented({ members: true });
  await show(<ActivityPage />);
  const rows = () => document.querySelectorAll(".deeds .row").length;
  expect(rows()).toBe(50);
  expect(shown()).toContain(text("deed.restored"));
  expect(shown()).toContain("Documents, Office PC");
  expect(shown()).toContain(`${text("deed.backups_deleted")}: 4`);
  // Nobody has the name that was tried, so it was not the admin.
  expect(shown()).toContain(text("activity.unknown"));
  expect(shown()).toContain(`${text("deed.restored")} (3×)`);
  await click(text("more"));
  expect(asked.at(-1)?.path).toMatch(/^\/activity\?.*before=\d+/);
  expect(rows()).toBe(74);
  expect([...document.querySelectorAll("button")].map((one) => one.textContent)).not.toContain(
    text("more"),
  );
});

it("has words for every deed", () => {
  for (const deed of DEEDS) expect(en[`deed.${deed}`]).toBeTruthy();
});

describe("a member", () => {
  it("opens every page without one request that is the admin's", async () => {
    serveInvented({ members: true, as: "Mara", alarms: true, lockDays: 3 });
    await show(<App />);
    await settle();
    expect(shown()).toContain("Office PC");
    expect(shown()).not.toContain("Home server");
    const runId = asked.length > 0 ? await newestRun() : 0;
    const open = [
      "/devices/1",
      "/devices/2",
      "/devices/1/search",
      "/devices/1/search?q=plan",
      "/devices/1/settings",
      "/jobs/1",
      "/runs",
      `/runs/${String(runId)}`,
      `/backups/${String(runId)}`,
      `/backups/${String(runId)}/changes`,
      "/devices/1/versions?path=D:/Office/Project plan.docx",
      "/settings",
    ];
    for (const page of open) {
      await go(page);
      expect(shown(), page).not.toContain(text("error.not_found"));
      expect(refused(), page).toEqual([]);
    }
    // Whoever types one of these addresses sees nothing, and nothing is asked.
    const closed = [
      "/statistics",
      "/activity",
      "/devices/1/new-job",
      "/devices/1/move",
      "/jobs/1/edit",
    ];
    for (const page of closed) {
      const before = asked.length;
      await go(page);
      expect(shown(), page).toContain(text("error.not_found"));
      expect(asked.length, page).toBe(before);
    }
    expect(asked.map(({ path }) => path).join(" ")).not.toMatch(
      /check|trials|copy|notices|statistics|members|activity|lock|suggestions|downloads/,
    );
  });

  async function newestRun(): Promise<number> {
    const answered = await fetch("/api/v1/runs?job_id=1&limit=1");
    const body: unknown = await answered.json();
    const id: unknown = Array.isArray(body) ? Reflect.get(Object(body[0]), "id") : null;
    if (typeof id !== "number") throw new Error("no run");
    return id;
  }

  it("sees no way to change anything", async () => {
    serveInvented({ members: true, as: "Mara" });
    await show(<App />);
    const names = [...document.querySelectorAll("nav a")].map((one) => one.textContent);
    expect(names).toEqual([
      text("nav.overview"),
      text("nav.files"),
      text("nav.runs"),
      text("nav.settings"),
    ]);
    expect(shown()).not.toContain(text("device.add"));
    await go("/devices/1");
    for (const label of ["job.new", "rename", "detach", "device.remove.short"] as const) {
      expect(shown()).not.toContain(text(label));
    }
    await go("/settings");
    expect(shown()).toContain(text("settings.access.as", { name: "Mara" }));
    await click(text("password.change"));
    expect(shown()).toContain(text("password.change.own"));
    // As if the other parts were not there.
    expect(document.querySelector(".page-tabs")).toBeNull();
    for (const part of ["told", "safe", "people"]) {
      await go(`/settings/${part}`);
      expect(shown()).toContain(text("error.not_found"));
      expect(document.querySelector(".settings-group")).toBeNull();
    }
    await go("/emergency");
    expect(shown()).toContain(text("error.not_found"));
    expect(document.querySelector(".sheet")).toBeNull();
  });

  it("is told when no computer is shared", async () => {
    serveInvented({ members: true, as: "Mara" }, ({ path }) => {
      if (path === "/devices" || path === "/jobs") return Response.json([]);
      return undefined;
    });
    await show(<App />);
    expect(shown()).toContain(text("given.none"));
    expect(shown()).toContain(text("given.none.text"));
    expect(shown()).not.toContain(text("device.add"));
  });

  it("reads that a computer needs a newer agent first", async () => {
    serveInvented({ members: true, as: "Mara", alarms: true });
    await show(<App />);
    await go("/devices/2");
    expect(shown()).toContain(text("given.update"));
    await go("/devices/1");
    expect(shown()).not.toContain(text("given.update"));
  });

  it("restores to where it was or into a folder of the jobs, there without overwriting", async () => {
    serveInvented({ members: true, as: "Mara" });
    await show(<App />);
    await go(`/backups/${String(await newestRun())}`);
    await click(text("restore.all"));
    const values = () =>
      [...dialog().querySelectorAll<HTMLInputElement>('[name="existing"]')].length;
    expect(values()).toBe(3);
    await press(dialog().querySelectorAll<HTMLElement>('[name="where"]')[1]);
    expect(values()).toBe(2);
    expect(dialog().textContent).not.toContain(text("restore.overwrite"));
    const below = [...dialog().querySelectorAll<HTMLInputElement>(".given-folder input")][0];
    if (!below) throw new Error("no folder below");
    type(below, "..\\Windows");
    await settle();
    expect(dialog().querySelector<HTMLButtonElement>("[type=submit]")?.disabled).toBe(true);
    type(below, "Back\\today");
    await settle();
    await answer(text("restore"));
    expect(sent.at(-1)?.body).toMatchObject({
      target: { type: "folder", path: "D:/Office/Back/today" },
      existing: "keep",
    });
    expect(location.pathname).toMatch(/^\/restores\/\d+$/);
    expect(asked.map(({ path }) => path).join(" ")).not.toContain("browse");
    expect(refused()).toEqual([]);
  });

  it("restores only on the computer the backup is from", async () => {
    serveInvented({ members: true, as: "Mara" });
    await show(<App />);
    await go(`/backups/${String(await newestRun())}`);
    await click(text("restore.all"));
    // Another computer is shared, too, and still no choice.
    expect(dialog().querySelector("#restore-device")).toBeNull();
    expect(dialog().querySelector<HTMLInputElement>('[name="where"]')?.checked).toBe(true);
  });
});

it("knows the rights in one place", () => {
  const [admin, member] = [rightsOf("admin"), rightsOf("member")];
  expect([admin.manage, admin.restoreAnywhere, admin.opens("activity")]).toEqual([
    true,
    true,
    true,
  ]);
  expect([member.manage, member.restoreAnywhere]).toEqual([false, false]);
  for (const page of ["statistics", "activity", "new_job", "edit_job", "move", "large"] as const) {
    expect(member.opens(page), page).toBe(false);
  }
  expect([member.opens("start"), member.opens("cover"), member.opens("at")]).toEqual([
    false,
    false,
    true,
  ]);
});

it("tells a member in plain words when the server refuses", async () => {
  serveInvented({ members: true }, ({ path }) =>
    path === "/overview" ? problem(403, "admin_only") : undefined,
  );
  await show(<DevicePage id={1} />);
  expect(shown()).toContain(text("error.admin_only"));
});
