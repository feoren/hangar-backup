// Finding a file on any computer, and the calendar that leads to a backup.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { App } from "./App";
import { RUNS_PER_PAGE } from "./api";
import { count } from "./format";
import { FindPage } from "./FindPage";
import { plusDays, plusMonths, weekdayOf, weeksOf } from "./moments";
import { findAddress, parseRoute } from "./router";
import { SnapshotPage } from "./SnapshotPage";
import {
  asked,
  clear,
  click,
  DEVICE,
  problem,
  RUN,
  serve,
  serveInvented,
  settle,
  show,
  shown,
} from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(clear);

const JOB_PATHS = ["/jobs", "/devices"];
const cards = () =>
  [...document.querySelectorAll(".found-there")].map((one) => ({
    device: one.querySelector("h2")?.textContent,
    names: [...(one.parentElement?.querySelectorAll(".entry-open") ?? [])].map(
      ({ textContent }) => textContent,
    ),
  }));
const press = async (label: string) => {
  const found = [...document.querySelectorAll<HTMLElement>("button")].find(
    (one) => one.getAttribute("aria-label") === label,
  );
  if (!found) throw new Error(`no button ${label}`);
  act(() => {
    found.click();
  });
  await settle();
};

describe("looking on all computers", () => {
  const hit = (path: string) => ({
    path,
    name: path.slice(path.lastIndexOf("/") + 1),
    type: "file",
    size: 10,
    modified_ns: 0,
    snapshot_id: 7,
    job_id: 1,
    backed_up_at: 1_700_000_000,
    in_newest: true,
  });

  /** The search of each computer waits for its answer; the rest is invented. */
  function held() {
    const waiting: { device: number; cursor: string | null; answer: (one: Response) => void }[] =
      [];
    serveInvented({});
    const invented = globalThis.fetch;
    globalThis.fetch = (input, init) => {
      const address = new URL(input instanceof Request ? input.url : input, "http://localhost");
      const device = /\/devices\/(\d+)\/search$/.exec(address.pathname)?.[1];
      if (device === undefined) return invented(input, init);
      return new Promise((answer) => {
        waiting.push({
          device: Number(device),
          cursor: address.searchParams.get("cursor"),
          answer,
        });
      });
    };
    const next = async (part: object) => {
      const first = waiting.shift();
      if (!first) throw new Error("nothing is asked");
      first.answer(
        part instanceof Response
          ? part
          : Response.json({ next: null, searched: 1, total: 1, incomplete: false, ...part }),
      );
      await settle();
      return first;
    };
    return { waiting, next };
  }

  it("keeps the words whole in the address", () => {
    const query = "50% & more #1";
    expect(parseRoute(findAddress(query))).toEqual({ page: "find", query });
    expect(parseRoute("/search")).toEqual({ page: "find", query: "" });
  });

  it("asks one computer after the other and groups what it finds", async () => {
    const { waiting, next } = held();
    await show(<FindPage query="plan" />);
    expect(waiting.map(({ device }) => device)).toEqual([1]);
    await next({ found: [hit("D:/One plan.txt")], next: "5", searched: 5, total: 9 });
    // The same computer until it is through.
    expect(waiting).toMatchObject([{ device: 1, cursor: "5" }]);
    await next({ found: [hit("D:/One plan.txt"), hit("D:/Two plan.txt")] });
    expect(waiting).toHaveLength(1);
    expect(waiting[0]?.device).not.toBe(1);
    const devices = document.querySelector("progress")?.max ?? 0;
    expect(devices).toBeGreaterThan(1);
    for (let left = devices - 1; left > 0; left -= 1) {
      await next({ found: left === 1 ? [hit("C:/Last plan.txt")] : [] });
    }
    expect(waiting).toEqual([]);
    expect(cards().map(({ names }) => names)).toEqual([
      ["One plan.txt", "Two plan.txt"],
      ["Last plan.txt"],
    ]);
    expect(document.querySelector('[role="status"]')?.textContent).toBe(
      text("browse.search.found", { count: count(3) }),
    );
    expect(document.querySelector("progress")).toBeNull();
  });

  it("stops when told to and goes on from there", async () => {
    const { waiting, next } = held();
    await show(<FindPage query="plan" />);
    await next({ found: [hit("D:/One plan.txt")], next: "5", searched: 5, total: 9 });
    await click(text("find.stop"));
    // What was asked for already changes nothing any more.
    await next({ found: [hit("D:/Late plan.txt")] });
    expect(waiting).toEqual([]);
    expect(cards()[0]?.names).toEqual(["One plan.txt"]);
    await click(text("browse.search.more"));
    expect(waiting).toMatchObject([{ device: 1, cursor: "5" }]);
  });

  it("goes on to the next computer when one fails, and offers it again", async () => {
    const { waiting, next } = held();
    await show(<FindPage query="plan" />);
    await next(problem(500, "internal"));
    expect(waiting).toHaveLength(1);
    expect(waiting[0]?.device).not.toBe(1);
    while (waiting.length > 0) await next({ found: [] });
    expect(shown()).toContain(text("error.internal"));
    // It has not looked everywhere, so it does not say that there is nothing.
    expect(shown()).not.toContain(text("browse.search.none", { query: "plan" }));
    await click(text("browse.search.more"));
    expect(waiting).toMatchObject([{ device: 1 }]);
  });

  it("asks no other computer when the words themselves are refused", async () => {
    const { waiting, next } = held();
    await show(<FindPage query="plan" />);
    await next(problem(400, "query"));
    expect(waiting).toEqual([]);
  });

  it("rests at a computer with a lot and looks at the others first", async () => {
    const { waiting, next } = held();
    await show(<FindPage query="plan" />);
    const many = Array.from({ length: 50 }, (_, at) => hit(`D:/${String(at)} plan.txt`));
    await next({ found: many, next: "5", searched: 5, total: 9 });
    expect(waiting[0]?.device).not.toBe(1);
  });

  it("says when nothing was found anywhere", async () => {
    const { waiting, next } = held();
    await show(<FindPage query="xyz" />);
    while (waiting.length > 0) await next({ found: [] });
    expect(shown()).toContain(text("browse.search.none", { query: "xyz" }));
  });

  it("leads to a backup where there is none yet", async () => {
    serve(({ path }) => (JOB_PATHS.includes(path) ? Response.json([]) : undefined));
    await show(<FindPage query="" />);
    expect(shown()).toContain(text("find.nowhere"));
    expect(document.querySelector("input")).toBeNull();
  });

  it("is open to a member, for the computers shared with them", async () => {
    history.replaceState(null, "", findAddress("re"));
    serveInvented({ members: true, as: "Mara" });
    await show(<App />);
    for (let part = 0; part < 20; part += 1) await settle();
    expect(cards().length).toBeGreaterThan(0);
    expect(asked.filter(({ status }) => status >= 400)).toEqual([]);
  });
});

describe("the days of a calendar", () => {
  const on = (year: number, month: number, day: number) => new Date(year, month - 1, day).getTime();

  it("begin with Monday and fill whole weeks", () => {
    // December 2026 begins on a Tuesday and has 31 days.
    const weeks = weeksOf(on(2026, 12, 17));
    expect(weeks).toHaveLength(5);
    expect(weeks[0]?.slice(0, 2)).toEqual([null, on(2026, 12, 1)]);
    expect(weeks.flat().filter((day) => day !== null)).toHaveLength(31);
    expect(weekdayOf(on(2026, 12, 14))).toBe(0);
  });

  it("go on over the change of the clocks and the ends of months", () => {
    expect(plusDays(on(2026, 3, 28), 2)).toBe(on(2026, 3, 30));
    expect(plusDays(on(2026, 12, 31), 1)).toBe(on(2027, 1, 1));
    expect(plusMonths(on(2026, 3, 31), -1)).toBe(on(2026, 2, 28));
    expect(plusMonths(on(2028, 2, 29), 12)).toBe(on(2029, 2, 28));
  });
});

describe("choosing a backup in the calendar", () => {
  const at = (month: number, day: number, hour = 12) =>
    new Date(2023, month - 1, day, hour).getTime() / 1000;
  const run = (id: number, started: number, more: object = {}) => ({
    ...RUN,
    id,
    started_at: started,
    finished_at: started + 60,
    state: "succeeded",
    stats: { ...RUN.stats, files_skipped: 0 },
    warnings: [],
    ...more,
  });
  const GAPS = { state: "warnings", stats: { ...RUN.stats, files_skipped: 3 } };
  const RUNS = [
    run(20, at(11, 14)),
    run(19, at(11, 10, 18)),
    run(18, at(11, 10, 9), GAPS),
    run(17, at(11, 8), GAPS),
    run(16, at(11, 7), { state: "failed", restorable: false }),
    run(15, at(10, 30)),
  ];

  const serveRuns = (runs = RUNS) => {
    serve(({ path }) => {
      const [address = "", query] = path.split("?");
      const one = /^\/runs\/(\d+)$/.exec(address)?.[1];
      if (one !== undefined) return Response.json(runs.find(({ id }) => id === Number(one)));
      if (address === "/runs") {
        const before = Number(new URLSearchParams(query).get("before") ?? Infinity);
        return Response.json(runs.filter(({ id }) => id < before).slice(0, RUNS_PER_PAGE));
      }
      if (address === "/devices") return Response.json([DEVICE]);
      if (address.endsWith("/entries")) return Response.json({ entries: [], next: null });
      return undefined;
    });
  };
  const open = async (id = 20) => {
    await show(<SnapshotPage id={id} path="C:/Users/me" />);
    act(() => {
      document.querySelector<HTMLElement>(".moment-open")?.click();
    });
    await settle();
  };
  const key = async (name: string, more: KeyboardEventInit = {}) => {
    act(() => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...more }),
      );
    });
    await settle();
  };
  const day = (number: number) => {
    const found = [...document.querySelectorAll<HTMLButtonElement>(".calendar td button")].find(
      (one) => one.querySelector("span")?.textContent === String(number),
    );
    if (!found) throw new Error(`no day ${String(number)}`);
    return found;
  };
  const choose = async (number: number) => {
    act(() => {
      day(number).click();
    });
    await settle();
  };
  const focused = () => document.activeElement?.querySelector("span")?.textContent;

  it("shows what each day has, for the eye and the ear", async () => {
    serveRuns();
    await open();
    expect(day(14).dataset.day).toBe("complete");
    // The best of the day counts, a day with nothing but gaps says so.
    expect(day(10).dataset.day).toBe("complete");
    expect(day(8).dataset.day).toBe("gaps");
    expect(day(7).dataset.day).toBeUndefined();
    expect(day(8).getAttribute("aria-label")).toContain(text("state.warnings"));
    expect(day(7).getAttribute("aria-label")).toContain(text("strip.none"));
    expect(day(10).getAttribute("aria-label")).toContain(text("moments.count", { count: 2 }));
    // Tab leads to just one of them.
    expect(document.querySelectorAll('.calendar td [tabindex="0"]')).toHaveLength(1);
  });

  it("opens the only backup of a day in the same folder", async () => {
    serveRuns();
    await open();
    await choose(8);
    expect(parseRoute(location.pathname + location.search)).toMatchObject({
      id: 17,
      path: "C:/Users/me",
    });
    expect(document.querySelector("dialog")).toBeNull();
  });

  it("asks for the time where a day has several", async () => {
    serveRuns();
    await open();
    await choose(10);
    const times = [...document.querySelectorAll<HTMLElement>(".calendar-times button")];
    expect(times).toHaveLength(2);
    act(() => {
      times[1]?.click();
    });
    expect(parseRoute(location.pathname)).toMatchObject({ id: 18 });
  });

  it("does nothing on a day without a backup", async () => {
    serveRuns();
    await open();
    await choose(7);
    expect(location.pathname).toBe("/");
    expect(document.querySelector("dialog")).not.toBeNull();
  });

  it("follows the keys of a calendar", async () => {
    serveRuns();
    await open();
    // November 14, 2023, was a Tuesday.
    expect(focused()).toBe("14");
    await key("ArrowLeft");
    expect(focused()).toBe("13");
    await key("ArrowUp");
    expect(focused()).toBe("6");
    await key("End");
    expect(focused()).toBe("12");
    await key("Home");
    expect(focused()).toBe("6");
    await key("ArrowDown");
    await key("ArrowRight");
    expect(focused()).toBe("14");
    // Not before the first backup, which was on October 30.
    await key("PageUp");
    expect(focused()).toBe("30");
    await key("ArrowLeft");
    expect(focused()).toBe("30");
    await key("PageDown");
    expect(focused()).toBe("30");
    expect(day(30).getAttribute("aria-label")).toContain("November");
    await key("ArrowLeft", { ctrlKey: true });
    expect(focused()).toBe("30");
  });

  it("loads what is older once somebody goes there", async () => {
    // One a day, two pages and a bit.
    const runs = Array.from({ length: RUNS_PER_PAGE * 2 + 5 }, (_, index) =>
      run(5000 - index, at(11, 14) - index * 86_400),
    );
    serveRuns(runs);
    await open(5000);
    const before = document.querySelector("h3")?.textContent;
    for (let month = 0; month < 3; month += 1) await press(text("moments.month.before"));
    for (let page = 0; page < 5; page += 1) await settle();
    expect(document.querySelector("h3")?.textContent).not.toBe(before);
    expect(document.querySelector('.calendar table[aria-busy="false"]')).not.toBeNull();
    expect(document.querySelectorAll(".calendar td [data-day]").length).toBeGreaterThan(20);
  });

  it("keeps the arrows for the ones right before and after", async () => {
    serveRuns();
    await show(<SnapshotPage id={19} path={null} />);
    await press(text("browse.older"));
    expect(parseRoute(location.pathname)).toMatchObject({ id: 18 });
    await press(text("browse.newer"));
    expect(parseRoute(location.pathname)).toMatchObject({ id: 20 });
  });
});
