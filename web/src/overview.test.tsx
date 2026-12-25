// What makes the overview quick to work with: the protection check, the filters of the history,
// what to do about gaps and the quick search, against the invented server.

import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { App } from "./App";
import { canLeaveOut } from "./Gaps";
import { Overview } from "./Overview";
import { groupsFor, QuickSearch } from "./QuickSearch";
import {
  fetchDevices,
  fetchJobs,
  fetchOverview,
  fetchRun,
  fetchRuns,
  type Device,
  type Job,
} from "./api";
import { pointsOf } from "./ProtectionCheck";
import { rightsOf, RightsContext } from "./rights";
import { historyAddress, parseRoute } from "./router";
import { History, RunPage } from "./Runs";
import { asked, clear, problem, sent, serveInvented, settle, show, shown, type } from "./testing";
import { text } from "./text";
import { NO_DAMAGE } from "./watch";

const ADDRESS = () => `${location.pathname}${location.search}`;

beforeEach(() => {
  // The invented backups run at their hour, so which one is the newest would hang on the time of day.
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 4, 15, 12));
  localStorage.clear();
  history.replaceState(null, "", "/");
  serveInvented();
});
afterEach(() => {
  vi.useRealTimers();
  clear();
});

const buttonOf = (label: string) => {
  const found = [...document.querySelectorAll("button")].find(
    (one) => (one.getAttribute("aria-label") ?? one.textContent) === label,
  );
  if (!found) throw new Error(`nothing to press: ${label}`);
  return found;
};
async function press(label: string) {
  act(() => {
    buttonOf(label).click();
  });
  await settle();
}
const has = (label: string) =>
  [...document.querySelectorAll("button")].some((one) => one.textContent === label);
const asMember = (page: ReactNode) => (
  <RightsContext value={rightsOf("member")}>{page}</RightsContext>
);
/** The newest run of the job "Family files" that ended like this. */
const runOf = async (state: "warnings" | "failed") => {
  const runs = await fetchRuns({ job: 3, before: null });
  const run = runs.ok ? runs.value.find((one) => one.state === state) : undefined;
  if (!run) throw new Error(`no run: ${state}`);
  return run;
};

describe("the protection check", () => {
  const points = () =>
    Object.fromEntries(
      [...document.querySelectorAll<HTMLElement>(".protect li")].map((li) => [
        li.querySelector("a")?.getAttribute("href") ?? li.textContent,
        li.dataset["point"],
      ]),
    );

  it("names what is open and leads there", async () => {
    await show(<Overview keySaved={false} />);
    // Right to its card, not only to the tab.
    expect(points()).toMatchObject({
      "/settings/safe?card=key": "open",
      "/settings/access?card=second-factor": "open",
    });
    const nothing = { notices: null, copy: null, factor: null, trials: null };
    const known = { devices: [], jobs: [], damage: NO_DAMAGE, keySaved: true };
    expect(pointsOf(known, nothing).map(({ to }) => to)).toEqual(
      expect.arrayContaining([
        "/settings/told?card=notices",
        "/settings/safe?card=copy",
        "/settings/safe?card=trials",
      ]),
    );
    expect(shown()).toContain(text("protect.key.hint"));
  });

  it("does not count as done what the server did not say", async () => {
    serveInvented({}, ({ path }) =>
      path === "/copy" || path === "/notices" ? problem(500, "internal") : undefined,
    );
    await show(<Overview keySaved />);
    const states = [...document.querySelectorAll<HTMLElement>(".protect li")].map(
      (li) => li.dataset["point"],
    );
    expect(states).toContain("unknown");
    expect(document.querySelector(".protect-good")).toBeNull();
  });

  it("stays hidden until something new is open", async () => {
    await show(<Overview keySaved />);
    await press(text("protect.hide"));
    expect(document.querySelector(".protect")).toBeNull();
    clear();
    await show(<Overview keySaved />);
    expect(document.querySelector(".protect")).toBeNull();
    clear();
    await show(<Overview keySaved={false} />);
    expect(document.querySelector(".protect")).not.toBeNull();
  });

  it("is not for whom the app does not say so", async () => {
    await show(asMember(<Overview />));
    expect(document.querySelector(".protection")).toBeNull();
  });
});

describe("the filters of the history", () => {
  it("stand in the address, and what is not a filter is left out", () => {
    const all = { device: null, job: null, result: null };
    expect(historyAddress(all)).toBe("/runs");
    const some = { device: 1, job: 2, result: "trouble" } as const;
    expect(historyAddress(some)).toBe("/runs?device=1&job=2&result=trouble");
    const route = parseRoute(historyAddress(some));
    expect(route).toEqual({ page: "runs", ...some });
    // The page hands its whole route on as the filter.
    expect(route.page === "runs" && historyAddress(route)).toBe(historyAddress(some));
    expect(parseRoute("/runs?device=x&job=-1&result=other")).toEqual({ page: "runs", ...all });
  });

  const select = (at: number) => {
    const found = document.querySelectorAll("select")[at];
    if (!found) throw new Error("no such choice");
    return found;
  };
  const choose = async (at: number, value: string) => {
    act(() => {
      select(at).value = value;
      select(at).dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
  };

  it("change the address and drop a job of another computer", async () => {
    await show(<History filter={{ device: null, job: 1, result: null }} />);
    await choose(0, "2");
    expect(ADDRESS()).toBe("/runs?device=2");
    await choose(2, "complete");
    expect(ADDRESS()).toBe("/runs?job=1&result=complete");
  });

  it("ask the server and say when nothing fits", async () => {
    await show(<History filter={{ device: 99, job: null, result: "trouble" }} />);
    const paths = asked.map(({ path }) => path).filter((path) => path.startsWith("/runs?"));
    expect(paths[0]).toContain("device_id=99&result=trouble");
    expect(shown()).toContain(text("filter.none"));
    expect(select(0).selectedOptions[0]?.textContent).toBe(text("filter.gone"));
    await press(text("filter.clear"));
    expect(ADDRESS()).toBe("/runs");
  });

  it("show only what has a problem", async () => {
    await show(<History filter={{ device: null, job: null, result: "trouble" }} />);
    const links = [...document.querySelectorAll('.rows a[href^="/runs/"]')];
    const states = links.map((link) => link.closest(".row")?.textContent ?? "");
    expect(states.length).toBeGreaterThan(0);
    expect(states.filter((row) => row.includes(text("state.succeeded")))).toEqual([]);
  });
});

describe("gaps", () => {
  it("leaves out just that file, and takes it back in", async () => {
    const { id } = await runOf("warnings");
    const run = await fetchRun(id);
    const first = run.ok ? run.value.warnings[0] : undefined;
    if (!first) throw new Error("no warning");
    const name = first.path.slice(first.path.lastIndexOf("/") + 1);
    await show(<RunPage id={id} />);
    const before = document.querySelectorAll(".warnings li").length;
    await press(text("large.leave_out.named", { name }));
    expect(sent.at(-1)?.body).toMatchObject({ excludes: [first.path] });
    expect(shown()).toContain(text("large.left_out", { name }));
    // This backup misses the file as before.
    expect(document.querySelectorAll(".warnings li").length).toBe(before);
    expect(shown()).toContain(text("state.warnings"));
    await press(text("large.take_in.named", { name }));
    expect(sent.at(-1)?.body).toMatchObject({ excludes: [] });
  });

  it("starts the backup again, unless there is a newer one", async () => {
    const [failed, gaps] = [await runOf("failed"), await runOf("warnings")];
    await show(<RunPage id={failed.id} />);
    expect(shown()).toContain(text("gaps.newer"));
    expect(has(text("gaps.again"))).toBe(false);
    clear();
    await show(<RunPage id={gaps.id} />);
    await press(text("gaps.again"));
    expect(sent.at(-1)?.method).toBe("POST");
    expect(sent.at(-1)?.path).toMatch(/^\/jobs\/3\/run/);
    // The computer is offline: the order waits, and there is no second one.
    expect(has(text("gaps.again"))).toBe(false);
    expect(has(text("cancel"))).toBe(true);
  });

  it("offers a member nothing", async () => {
    await show(asMember(<RunPage id={(await runOf("warnings")).id} />));
    expect(document.querySelectorAll(".warnings li").length).toBeGreaterThan(0);
    expect(has(text("gaps.again"))).toBe(false);
    expect(has(text("large.leave_out"))).toBe(false);
  });

  it("never offers a pattern that hits more or something else", async () => {
    const jobs = await fetchJobs();
    const devices = await fetchDevices();
    if (!jobs.ok || !devices.ok) throw new Error("no data");
    const job = jobs.value.find(({ id }) => id === 1);
    const device = devices.value.find(({ id }) => id === 1);
    if (!job || !device) throw new Error("no job");
    const can = (path: string, code = "file_in_use", of: Job = job) =>
      canLeaveOut({ path, message: "", reason: { code, detail: null } }, of, device);
    expect(can("D:/Office/a.pst")).toBe(true);
    // The source itself, a drive, another place, a sign of patterns, an unreadable name.
    expect(can("D:/Office")).toBe(false);
    expect(can("d:/office")).toBe(false);
    expect(can("D:")).toBe(false);
    expect(can("E:/a.pst")).toBe(false);
    expect(can("D:/Office/a*.pst")).toBe(false);
    expect(can("D:/Office/a\uFFFD.pst")).toBe(false);
    // What was only gone for a moment, and what an image holds anyway.
    expect(can("D:/Office/a.pst", "file_gone")).toBe(false);
  });
});

describe("the quick search", () => {
  const known = async () => {
    const [devices, jobs, overview] = await Promise.all([
      fetchDevices(),
      fetchJobs(),
      fetchOverview(),
    ]);
    if (!devices.ok || !jobs.ok || !overview.ok) throw new Error("no data");
    return { devices: devices.value, jobs: jobs.value, overview: overview.value };
  };
  const labels = (groups: ReturnType<typeof groupsFor>) =>
    groups.flatMap(({ entries }) => entries.map(({ label }) => label));
  const field = () => {
    const found = document.querySelector<HTMLInputElement>("[role=combobox]");
    if (!found) throw new Error("no field");
    return found;
  };
  const key = async (name: string, more: KeyboardEventInit = {}, on: EventTarget = field()) => {
    act(() => {
      on.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true, ...more }));
    });
    await settle();
  };
  const chosen = () => document.querySelector("[role=option][aria-selected=true]");

  it("offers only what whoever is signed in may do", async () => {
    const all = await known();
    const start = text("quick.start", { job: "Photos" });
    expect(labels(groupsFor("", rightsOf("admin"), all))).toContain(start);
    const member = labels(groupsFor("", rightsOf("member"), all));
    expect(member).not.toContain(start);
    expect(member).not.toContain(text("settings.told"));
    expect(member).not.toContain(text("activity"));
    expect(member).toContain(text("settings.access"));
  });

  it("leads to a single setting and to the pages beside the menu", async () => {
    const all = await known();
    const found = (typed: string, role: "admin" | "member") =>
      groupsFor(typed, rightsOf(role), all).flatMap(({ entries }) =>
        entries.map(({ does }) => ("to" in does ? does.to : "")),
      );
    expect(found(text("copy2"), "admin")).toContain("/settings/safe?card=copy");
    expect(found(text("copy2"), "member")).not.toContain("/settings/safe?card=copy");
    expect(found(text("password.label"), "member")).toContain("/settings/access?card=password");
    expect(found("", "admin")).toEqual(expect.arrayContaining(["/search", "/emergency"]));
    expect(found("", "member")).toContain("/search");
    expect(found("", "member")).not.toContain("/emergency");
    // Without a word the tabs are enough.
    expect(found("", "admin")).not.toContain("/settings/safe?card=copy");
  });

  it("does not start what could not begin", async () => {
    const all = await known();
    const start = text("quick.start", { job: "Photos" });
    const but = (change: Partial<Device>) => ({
      ...all,
      devices: all.devices.map((device) => ({ ...device, ...change })),
    });
    expect(labels(groupsFor("", rightsOf("admin"), but({ detached: true })))).not.toContain(start);
    expect(labels(groupsFor("", rightsOf("admin"), undefined))).not.toContain(start);
  });

  it("finds words in any order, without accents, and searches files for the rest", async () => {
    const all = await known();
    expect(labels(groupsFor("pc phot", rightsOf("admin"), all))).toContain("Photos");
    expect(labels(groupsFor("PHÓTOS", rightsOf("admin"), all))).toContain("Photos");
    expect(labels(groupsFor("a&b c", rightsOf("admin"), all))).toEqual([
      text("quick.files", { query: "a&b c" }),
    ]);
  });

  it("goes with the arrow keys and Enter", async () => {
    let closed = 0;
    await show(
      <QuickSearch
        close={() => {
          closed += 1;
        }}
      />,
    );
    expect(chosen()?.textContent).toBe(text("nav.overview"));
    expect(field().getAttribute("aria-activedescendant")).toBe(chosen()?.id);
    await key("ArrowDown");
    expect(chosen()?.textContent).toBe(text("nav.files"));
    await key("ArrowUp");
    await key("ArrowUp");
    expect(chosen()).toBe([...document.querySelectorAll("[role=option]")].at(-1));
    type(field(), "a&b c");
    await key("Enter", { isComposing: true });
    expect(closed).toBe(0);
    await key("Enter");
    expect(closed).toBe(1);
    expect(ADDRESS()).toBe("/search?q=a%26b+c");
  });

  it("starts a backup and goes to its job", async () => {
    await show(<QuickSearch close={() => undefined} />);
    type(field(), text("quick.start", { job: "Photos" }));
    await key("Enter");
    expect(sent.at(-1)?.path).toBe("/jobs/2/run");
    expect(ADDRESS()).toBe("/jobs/2");
  });

  it("opens with the keys, but not over another question", async () => {
    await show(<App />);
    await key("k", { ctrlKey: true, altKey: true }, document);
    expect(document.querySelector("dialog")).toBeNull();
    await key("k", { ctrlKey: true }, document);
    await key("k", { ctrlKey: true }, document);
    expect(document.querySelectorAll("[role=combobox]").length).toBe(1);
  });
});
