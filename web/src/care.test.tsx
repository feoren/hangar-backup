// Pausing a computer, its limit, waking it, the weekly report and newer agents, against the
// invented server, which holds to the wire types.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { comingMoment } from "./days";
import { DevicePage, DeviceSettingsPage } from "./DevicePage";
import { Overview } from "./Overview";
import { nextMorning } from "./Pause";
import { quotaLevel } from "./Quota";
import { en } from "./reasons/en";
import { History, JobPage, RunPage } from "./Runs";
import { Settings } from "./Settings";
import { clear, click, problem, sent, serveInvented, settle, show, shown, type } from "./testing";
import { text } from "./text";
import { weeklyAt } from "./watch";

const SESSION = {
  session: {
    state: "signed_in",
    serverVersion: "0.2.0",
    recoveryKeySaved: true,
    role: "admin",
    name: null,
    hasMembers: false,
  },
  refresh: () => Promise.resolve(),
} as const;

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(clear);

const calls = () => sent.map(({ method, path }) => `${method} ${path}`);
const dialog = () => document.querySelector("dialog");
async function press(element: Element | null | undefined) {
  if (!(element instanceof HTMLElement)) throw new Error("nothing to press");
  act(() => {
    element.click();
  });
  await settle();
}
const answer = (label: string) =>
  press([...(dialog()?.querySelectorAll("button") ?? [])].find((one) => one.textContent === label));
function select(element: Element | null, value: string) {
  if (!(element instanceof HTMLSelectElement)) throw new Error("no select");
  act(() => {
    element.value = value;
    element.dispatchEvent(new Event("change", { bubbles: true }));
  });
}
/** What the invented server says, for a look at one computer or run. */
async function ask(path: string): Promise<unknown> {
  return (await fetch(`/api/v1${path}`)).json();
}
async function idOf(path: string, fits: (one: Record<string, unknown>) => boolean) {
  const list = await ask(path);
  if (!Array.isArray(list)) throw new Error("no list");
  const found: unknown = list.find(fits);
  if (typeof found !== "object" || found === null || !("id" in found)) throw new Error("none");
  return Number(found.id);
}

describe("the times of a pause", () => {
  const at = (day: number, hour: number, minute = 0) =>
    new Date(2026, 11, day, hour, minute).getTime();

  it("ends in the morning, after midnight in the one that comes", () => {
    expect(nextMorning(at(24, 22))).toBe(at(25, 7));
    expect(nextMorning(at(24, 8))).toBe(at(25, 7));
    expect(nextMorning(at(24, 1, 30))).toBe(at(24, 7));
    expect(nextMorning(at(31, 23))).toBe(new Date(2027, 0, 1, 7).getTime());
  });

  it("names a moment to come as short as it can", () => {
    expect(comingMoment(at(24, 18), at(24, 17), "de")).toBe("18:00");
    expect(comingMoment(at(25, 7), at(24, 17), "de")).toBe("morgen, 07:00");
    expect(comingMoment(at(28, 7), at(24, 17), "de")).toContain("28");
  });
});

describe("a paused computer", () => {
  it.each([
    ["pause.hour", 60],
    ["pause.open", null],
  ] as const)("is paused: %s", async (label, minutes) => {
    serveInvented();
    await show(<DevicePage id={1} />);
    expect(document.querySelector(".paused")).toBeNull();
    await click(text(label));
    expect(sent).toMatchObject([{ method: "PUT", path: "/devices/1/pause", body: { minutes } }]);
    expect(document.querySelector(".paused")).not.toBeNull();
    // It may still get another end.
    expect(shown()).toContain(text("pause.change"));
    await click(text("pause.resume"));
    expect(calls()).toEqual(["PUT /devices/1/pause", "DELETE /devices/1/pause"]);
    expect(document.querySelector(".paused")).toBeNull();
    // The button is gone, so the message takes its focus.
    expect(document.activeElement?.textContent).toContain(text("pause.over"));
  });

  it("is paused until the morning in whole minutes of at most a day", async () => {
    serveInvented();
    await show(<DevicePage id={1} />);
    const expected = (nextMorning(Date.now()) - Date.now()) / 60_000;
    await click(text("pause.morning"));
    const body = sent[0]?.body;
    const minutes =
      typeof body === "object" && body && "minutes" in body ? Number(body.minutes) : 0;
    expect(Number.isInteger(minutes)).toBe(true);
    expect(Math.abs(minutes - expected)).toBeLessThanOrEqual(1.1);
  });

  it("offers nothing where the agent cannot pause", async () => {
    serveInvented({}, ({ path }) =>
      path === "/devices"
        ? Response.json([
            {
              id: 1,
              name: "Old one",
              platform: "windows",
              os_version: "Windows 11",
              agent_version: "0.1.0",
              enrolled_at: 1_700_000_000,
              last_seen_at: 1_700_000_000,
              online: true,
            },
          ])
        : undefined,
    );
    await show(<DevicePage id={1} />);
    expect(shown()).toContain("Old one");
    expect(document.querySelector(".pause-menu")).toBeNull();
    expect(document.querySelector(".quota")).toBeNull();
    expect(document.querySelector(".updates")).toBeNull();
    expect(shown()).not.toContain(text("wake"));
  });

  it("goes on first when somebody wants a backup now", async () => {
    serveInvented();
    await show(<DevicePage id={1} />);
    await click(text("pause.hour"));
    await click(text("run.start"));
    expect(calls()).toEqual(["PUT /devices/1/pause"]);
    expect(dialog()?.textContent).toContain(text("pause.ask"));
    await answer(text("pause.ask.go"));
    expect(calls().slice(1, 2)).toEqual(["DELETE /devices/1/pause"]);
    expect(calls()[2]).toMatch(/^POST \/jobs\/\d+\/run$/);
    expect(dialog()).toBeNull();
    expect(document.querySelector(".paused")).toBeNull();
  });

  it("asks too when it was paused since the page was read", async () => {
    serveInvented({}, ({ method, path }) =>
      method === "POST" && path.endsWith("/run") ? problem(409, "paused") : undefined,
    );
    await show(<DevicePage id={1} />);
    await click(text("run.start"));
    expect(dialog()?.textContent).toContain(text("pause.ask"));
    expect(document.querySelector(".error")).toBeNull();
  });

  it("holds its running backup and says when that goes on", async () => {
    serveInvented({ alarms: true });
    const jobs = await idOf("/jobs", (job) => job.device_id === 3);
    await show(<JobPage id={jobs} />);
    expect(document.querySelector("progress")).toBeNull();
    const until = text("pause.waits", { when: "" }).trim();
    expect(document.querySelector(".progress")?.textContent).toContain(until);
    await click(text("pause.resume"));
    expect(document.querySelector("progress")).not.toBeNull();
    expect(document.querySelector(".progress")?.textContent).not.toContain(until);
  });

  it("is named calmly in the overview, apart from what needs a look", async () => {
    serveInvented({ alarms: true });
    await show(<Overview />);
    expect(shown()).toContain(text("health.paused", { names: "MacBook Air" }));
    const paused = [...document.querySelectorAll(".device")].find((one) =>
      one.textContent.startsWith("MacBook Air"),
    );
    // Resuming is all there is to do.
    expect(paused?.querySelector(".pause-menu")).toBeNull();
    expect(paused?.querySelector(".paused button")).not.toBeNull();
  });

  it("keeps a run that waited too long apart from a failure", async () => {
    serveInvented({ alarms: true });
    const id = await idOf(
      "/runs?limit=200",
      (run) => run.state === "failed" && run.postponed === true,
    );
    await show(<RunPage id={id} />);
    expect(document.querySelector('[data-state="postponed"]')?.textContent).toContain(
      text("state.postponed"),
    );
    expect(document.querySelector('[data-state="failed"]')).toBeNull();
    expect(document.querySelector(".notice.still")?.textContent).toContain(en.paused);
    clear();
    await show(<History />);
    expect(shown()).toContain(text("state.held"));
  });
});

describe("the limit of a computer", () => {
  it("is calm, then near, then full", () => {
    const quota = (usedBytes: number, bytes: number | null = 100) => ({
      bytes,
      usedBytes,
      measuredMs: 1,
    });
    expect(quotaLevel(null)).toBe("none");
    expect(quotaLevel(quota(50, null))).toBe("none");
    expect(quotaLevel(quota(79))).toBe("fine");
    expect(quotaLevel(quota(80))).toBe("near");
    expect(quotaLevel(quota(100))).toBe("full");
    expect(quotaLevel(quota(130))).toBe("full");
  });

  it("is set in GB or TB and taken away again", async () => {
    serveInvented();
    await show(<DeviceSettingsPage id={1} />);
    expect(document.querySelector(".quota meter")).toBeNull();
    await click(text("quota.set"));
    const input = document.querySelector<HTMLInputElement>("#quota-amount");
    if (!input) throw new Error("no field");
    type(input, "3");
    expect(dialog()?.textContent).toContain(text("quota.too_small"));
    select(document.querySelector("dialog select"), "TB");
    type(input, "1.5");
    expect(dialog()?.textContent).not.toContain(text("quota.too_small"));
    await answer(text("save"));
    expect(sent[0]).toMatchObject({ path: "/devices/1/quota", body: { bytes: 1.5e12 } });
    expect(document.querySelector(".quota meter")?.getAttribute("data-level")).toBe("fine");
    await click(text("quota.change"));
    await answer(text("quota.remove"));
    expect(sent[1]).toMatchObject({ path: "/devices/1/quota", body: { bytes: null } });
    expect(document.querySelector(".quota meter")).toBeNull();
  });

  it("names the ways out when it comes near", async () => {
    serveInvented({ alarms: true });
    await show(<DeviceSettingsPage id={4} />);
    const card = document.querySelector(".quota");
    expect(card?.textContent).toContain(text("quota.near"));
    const ways = [...(card?.querySelectorAll("li a") ?? [])].map((a) => a.getAttribute("href"));
    expect(ways).toHaveLength(2);
    expect(ways[1]).toBe(`${ways[0] ?? ""}/edit`);
    clear();
    await show(<Overview />);
    expect(document.querySelector(".quota-near")?.textContent).toContain(text("quota.near"));
  });

  it("refuses a backup when it is reached and says why", async () => {
    serveInvented();
    await fetch("/api/v1/devices/1/quota", {
      method: "PUT",
      body: JSON.stringify({ bytes: 2e9 }),
    });
    await show(<DeviceSettingsPage id={1} />);
    expect(document.querySelector(".quota .notice")?.textContent).toContain(
      text("quota.full.text"),
    );
    clear();
    await show(<DevicePage id={1} />);
    // Beside the jobs it says so as well, with the way to the limit.
    expect(document.querySelector('.notice a[href="/devices/1/settings"]')).not.toBeNull();
    await click(text("run.start"));
    expect(document.querySelector(".start-run .error")?.textContent).toBe(text("error.quota"));
  });
});

it("wakes a computer for its planned backups", async () => {
  serveInvented();
  await show(<DeviceSettingsPage id={1} />);
  await click(text("wake"));
  expect(sent).toEqual([]);
  const form = [...document.querySelectorAll("form")].find((one) =>
    one.textContent.includes(text("wake")),
  );
  await press(form?.querySelector("[type=submit]"));
  expect(sent.find(({ path }) => path.endsWith("/wake"))).toMatchObject({
    method: "PUT",
    path: "/devices/1/wake",
    body: { wake: true },
  });
});

describe("the weekly report", () => {
  it("keeps its hour for the reader, also over midnight and the end of the week", () => {
    const monday = { weekday: 1, hour: 0, offsetMinutes: 60 };
    expect(weeklyAt(monday, 60)).toEqual(monday);
    expect(weeklyAt(monday, 120)).toEqual({ weekday: 1, hour: 1, offsetMinutes: 120 });
    expect(weeklyAt(monday, 0)).toEqual({ weekday: 7, hour: 23, offsetMinutes: 0 });
    expect(weeklyAt({ weekday: 7, hour: 23, offsetMinutes: 0 }, 60)).toEqual(monday);
  });

  it("is chosen beside the events and can be tried", async () => {
    serveInvented();
    await show(<Settings {...SESSION} tab="told" />);
    const part = () => document.querySelector(".weekly");
    expect(shown()).toContain(text("notices.event.quota_near"));
    const [day, hour] = part()?.querySelectorAll("select") ?? [];
    select(day ?? null, "5");
    await settle();
    expect(sent.at(-1)?.body).toMatchObject({ weekly: { weekday: 5, hour: 8 } });
    select(hour ?? null, "18");
    await settle();
    expect(sent.at(-1)?.body).toMatchObject({ weekly: { weekday: 5, hour: 18 } });
    await click(text("weekly.test"));
    expect(calls().at(-1)).toBe("POST /notices/weekly/test");
    expect(part()?.textContent).toContain(text("weekly.sent"));
    await click(text("weekly.on"));
    expect(sent.at(-1)?.body).toMatchObject({ weekly: null });
    expect(part()?.querySelector("select")).toBeNull();
  });
});

describe("newer agents", () => {
  it("are not mentioned where there are none", async () => {
    serveInvented();
    await show(<Overview />);
    expect(document.querySelector(".updates")).toBeNull();
  });

  it("go to the chosen computers at once, and only after asking", async () => {
    serveInvented({ alarms: true });
    await show(<Overview />);
    expect(shown()).toContain(text("update.several", { count: 3 }));
    await press(document.querySelector(".updates button"));
    expect(sent).toEqual([]);
    await press(dialog()?.querySelectorAll("input")[1]);
    await answer(text("update.go.several", { count: 2 }));
    expect(calls().sort()).toEqual(["POST /devices/1/update", "POST /devices/4/update"]);
    expect(dialog()).toBeNull();
    const part = document.querySelector(".updates");
    expect(part?.textContent).toContain(
      text("update.ordered", { names: "Office PC, Home server" }),
    );
    expect(document.activeElement).toBe(part);
  });

  it("keep the one that was refused, with the reason", async () => {
    serveInvented({ alarms: true }, ({ path }) =>
      path === "/devices/4/update" ? problem(409, "unsupported") : undefined,
    );
    await show(<Overview />);
    await press(document.querySelector(".updates button"));
    await answer(text("update.go.several", { count: 3 }));
    expect(dialog()?.querySelector(".error")?.textContent).toBe(text("error.unsupported"));
  });

  it("say why one did not work and can be tried again", async () => {
    serveInvented({ alarms: true });
    await show(<DevicePage id={2} />);
    const part = () => document.querySelector(".updates");
    expect(part()?.textContent).toContain(text("update.failed"));
    expect(part()?.textContent).toContain(en.update_taken_back);
    await press(part()?.querySelector("button"));
    await answer(text("update.go"));
    expect(calls()).toEqual(["POST /devices/2/update"]);
    // The laptop is offline: it follows when it is back.
    expect(part()?.textContent).toContain(text("update.offline"));
    expect(part()?.querySelector("button")).toBeNull();
  });

  it("takes it as done when somebody else was faster", async () => {
    serveInvented({ alarms: true }, ({ path }) =>
      path === "/devices/1/update" ? problem(409, "no_update") : undefined,
    );
    await show(<DevicePage id={1} />);
    await press(document.querySelector(".updates button"));
    await answer(text("update.go"));
    expect(dialog()).toBeNull();
  });
});
