// The timeline, comparing versions, the storage map, groups of computers and the overview somebody
// arranged.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { App } from "./App";
import { CompareDialog, type Version } from "./Compare";
import { parseRoute, snapshotAddress } from "./router";
import {
  asked,
  clear,
  click,
  DEVICE,
  problem,
  RUN,
  sent,
  serve,
  serveInvented,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/");
  localStorage.clear();
});
afterEach(() => {
  clear();
  localStorage.clear();
});

const all = <E extends Element = HTMLElement>(selector: string) => [
  ...document.querySelectorAll<E>(selector),
];
const wait = async (ms: number) => {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
  await settle();
};
const settled = async () => {
  for (let part = 0; part < 12; part += 1) await settle();
};
const named = (label: string) => {
  const found = all("button, a").find((one) => one.getAttribute("aria-label") === label);
  if (!found) throw new Error(`nothing is called ${label}`);
  return found;
};
const press = async (element: HTMLElement | undefined) => {
  if (!element) throw new Error("nothing to press");
  element.focus();
  act(() => {
    element.click();
  });
  await settle();
};
const slider = () => {
  const found = document.querySelector<HTMLInputElement>('input[type="range"]');
  if (!found) throw new Error("no slider");
  return found;
};
const open = async (address: string) => {
  history.replaceState(null, "", address);
  await show(<App />);
  await settled();
};

describe("the timeline of a backup", () => {
  const FOLDER = "C:/Users/me";
  const run = (id: number) => ({
    ...RUN,
    id,
    state: "succeeded",
    started_at: 1_700_000_000 + id * 86_400,
    finished_at: 1_700_000_060 + id * 86_400,
    warnings: [],
  });
  /** Three backups; the oldest does not have the folder. */
  const serveRuns = () => {
    const seen: string[] = [];
    serveInvented({}, ({ path }) => {
      const [address = ""] = path.split("?");
      const one = /^\/runs\/(\d+)$/.exec(address)?.[1];
      if (one !== undefined) return Response.json(run(Number(one)));
      if (address === "/runs") return Response.json([run(3), run(2), run(1)]);
      if (address === "/devices") return Response.json([DEVICE]);
      const inside = /^\/snapshots\/(\d+)\/entries$/.exec(address)?.[1];
      if (inside === undefined) return undefined;
      seen.push(inside);
      if (inside === "1" && path.includes("path=")) return problem(404, "not_found");
      const name = `note ${inside}.txt`;
      const entry = { path: `${FOLDER}/${name}`, name, type: "file", size: 10, modified_ns: 0 };
      return Response.json({ entries: [entry], next: null });
    });
    return seen;
  };
  const place = () => parseRoute(location.pathname + location.search);

  it("goes to another backup and stays in the folder, and loads only where it rests", async () => {
    const seen = serveRuns();
    await open(snapshotAddress(3, FOLDER));
    expect(shown()).toContain("note 3.txt");
    expect([slider().min, slider().max, slider().value]).toEqual(["0", "2", "2"]);
    const steps = history.length;
    const newest = slider().getAttribute("aria-valuetext");
    slider().focus();
    type(slider(), "0");
    type(slider(), "1");
    // At once: the date. Nothing is loaded yet.
    expect(slider().getAttribute("aria-valuetext")).not.toBe(newest);
    expect(document.querySelector(".moment-open")?.textContent).toBe(
      slider().getAttribute("aria-valuetext"),
    );
    expect(place()).toMatchObject({ id: 3 });
    await wait(300);
    expect(place()).toMatchObject({ id: 2, path: FOLDER });
    expect(shown()).toContain("note 2.txt");
    expect(shown()).not.toContain("note 3.txt");
    expect(seen).not.toContain("1");
    // Same place in the history of the browser, same place for the keys.
    expect(history.length).toBe(steps);
    expect(document.activeElement).toBe(slider());
  });

  it("says so where the folder did not exist, and goes on from there", async () => {
    serveRuns();
    await open(snapshotAddress(3, FOLDER));
    type(slider(), "0");
    await wait(300);
    expect(place()).toMatchObject({ id: 1, path: FOLDER });
    expect(shown()).toContain(text("browse.missing"));
    type(slider(), "2");
    await wait(300);
    expect(shown()).toContain("note 3.txt");
  });

  it("follows the arrows, which keep the focus at the end", async () => {
    serveRuns();
    await open(snapshotAddress(2, FOLDER));
    await press(named(text("browse.newer")));
    await settled();
    expect(place()).toMatchObject({ id: 3, path: FOLDER });
    expect(slider().value).toBe("2");
    const newer = named(text("browse.newer"));
    expect(newer.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(newer);
    await press(newer);
    expect(place()).toMatchObject({ id: 3 });
  });
});

describe("the versions of a file", () => {
  const FILE = "D:/Office/Meeting notes/Weekly.md";
  const address = `/devices/1/versions?${new URLSearchParams({ path: FILE }).toString()}`;
  const content = () => document.querySelector(".through pre")?.textContent ?? "";

  it("are gone through with the timeline", async () => {
    serveInvented();
    await open(address);
    const newest = content();
    expect(newest).toContain("Weekly");
    const rows = all(".versions li");
    expect(rows[0]?.getAttribute("aria-current")).toBe("true");
    type(slider(), String(rows.length - 2));
    expect(content()).toBe(newest);
    await wait(300);
    await settled();
    expect(content()).toContain("Weekly");
    expect(content()).not.toBe(newest);
    expect(all(".versions li")[1]?.getAttribute("aria-current")).toBe("true");
  });

  it("are compared, each with the one before, or with any other", async () => {
    serveInvented();
    await open(address);
    await press(all(".versions button").find((one) => one.title === text("compare")));
    await settled();
    const [older, newer] = all<HTMLSelectElement>("dialog select");
    expect([older?.value, newer?.value]).toEqual(["0", "0"]);
    expect(all("dialog .diff del").length).toBeGreaterThan(0);
    expect(all("dialog .diff ins").length).toBeGreaterThan(0);
    const before = document.querySelector("dialog .diff")?.textContent;
    act(() => {
      if (!older) return;
      older.value = "1";
      older.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settled();
    expect(document.querySelector("dialog .diff")?.textContent).not.toBe(before);
    // The older one can come back right from here.
    await click(text("compare.restore"));
    await settled();
    expect(all("dialog")).toHaveLength(1);
    expect(document.querySelector("dialog .diff")).toBeNull();
    expect(asked.filter(({ status }) => status >= 400)).toEqual([]);
  });

  it("are compared among the changes between two backups", async () => {
    serveInvented();
    await open(address);
    const link = all<HTMLAnchorElement>('.versions a[href^="/backups/"]')[0];
    const id = /\/backups\/(\d+)/.exec(link?.getAttribute("href") ?? "")?.[1] ?? "";
    clear();
    await open(`/backups/${id}/changes`);
    const button = named(text("compare.of", { name: "Weekly.md" }));
    await press(button);
    await settled();
    expect(document.querySelector("dialog h2")?.textContent).toBe(
      text("compare.of", { name: "Weekly.md" }),
    );
    expect(all("dialog .diff-row").length).toBeGreaterThan(0);
    // Two backups are chosen already: no other versions here.
    expect(all("dialog select")).toHaveLength(0);
  });
});

describe("comparing two versions", () => {
  const OLDER: Version = { snapshot: 1, size: 10, backedUpAt: 1_700_000_000 };
  const NEWER: Version = { snapshot: 2, size: 12, backedUpAt: 1_700_086_400 };
  const compare = async (answers: Record<string, () => Response>) => {
    serve(({ path }) => {
      const id = /^\/snapshots\/(\d+)\/preview/.exec(path)?.[1];
      return id === undefined ? undefined : answers[id]?.();
    });
    await show(
      <CompareDialog
        path="C:/a.txt"
        platform="windows"
        older={OLDER}
        newer={NEWER}
        nowMs={1_700_100_000_000}
        restore={() => undefined}
        close={() => undefined}
      />,
    );
    await settled();
  };
  const words = (value: string, more: Record<string, string> = {}) =>
    new Response(value, { headers: { "content-type": "text/plain; charset=utf-8", ...more } });
  const picture = () => new Response("", { headers: { "content-type": "image/png" } });
  const lines = (count: number) =>
    Array.from({ length: count }, (_, at) => `line ${String(at)}`).join("\n");

  it("marks what changed with more than a color", async () => {
    await compare({
      1: () => words("same\nthe old house\nend"),
      2: () => words("same\nthe new house\nend\nmore"),
    });
    expect(all("mark").map(({ textContent }) => textContent)).toEqual(["old", "new"]);
    expect(all('[data-what="removed"] .diff-sign').map((one) => one.textContent)).toEqual(["−"]);
    expect(all('[data-what="added"] .diff-sign').map((one) => one.textContent)).toEqual(["+", "+"]);
    expect(document.querySelector(".compare-said")?.textContent).toBe(
      `${text("compare.removed", { count: 1 })}, ${text("compare.added", { count: 2 })}`,
    );
  });

  it("shows a file as text and never as part of the page", async () => {
    await compare({
      1: () => words("a"),
      2: () => words("<img src=x onerror=alert(1)>"),
    });
    expect(document.querySelector("dialog img")).toBeNull();
    expect(document.querySelector(".diff")?.textContent).toContain("<img src=x");
  });

  it("folds what is the same and opens it at a click", async () => {
    await compare({
      1: () => words(`${lines(40)}\nold`),
      2: () => words(`${lines(40)}\nnew`),
    });
    const before = all(".diff-row").length;
    expect(before).toBeLessThan(8);
    await click(text("compare.folded", { count: 37 }));
    expect(all(".diff-row").length).toBeGreaterThanOrEqual(41);
    expect(document.querySelector(".diff-fold")).toBeNull();
    // The button is gone, the place is not.
    expect(document.activeElement).toBe(document.querySelector(".diff"));
  });

  it("says when both are the same, or differ only in their line ends", async () => {
    await compare({ 1: () => words("a\nb"), 2: () => words("a\nb") });
    expect(shown()).toContain(text("compare.same"));
    clear();
    await compare({ 1: () => words("a\nb"), 2: () => words("a\r\nb") });
    expect(shown()).toContain(text("compare.line_ends"));
  });

  it("says what it cannot compare", async () => {
    await compare({ 1: () => words("a"), 2: picture });
    expect(shown()).toContain(text("compare.unlike"));
    clear();
    await compare({ 1: () => problem(415, "no_preview"), 2: picture });
    expect(shown()).toContain(text("compare.unlike"));
    clear();
    await compare({ 1: () => words("x\n".repeat(60_000)), 2: () => words("y") });
    expect(shown()).toContain(text("compare.too_long"));
  });

  it("offers to try again when the server cannot be asked", async () => {
    let fails = true;
    const answer = () => (fails ? problem(500, "internal") : words("a"));
    await compare({ 1: answer, 2: () => words("b") });
    expect(document.querySelector(".diff")).toBeNull();
    fails = false;
    await click(text("retry"));
    await settled();
    expect(document.querySelector(".diff")).not.toBeNull();
  });

  it("lays pictures over each other, with a line that the keys move", async () => {
    await compare({ 1: picture, 2: picture });
    const [before, after] = all<HTMLImageElement>(".split img");
    expect([before?.alt, after?.alt]).toEqual([text("compare.older"), text("compare.newer")]);
    expect(slider().getAttribute("aria-label")).toBe(text("compare.slider"));
    type(slider(), "20");
    expect(slider().getAttribute("aria-valuetext")).toBe(
      text("compare.share", { older: "20", newer: "80" }),
    );
    expect(after?.style.clipPath).toContain("20%");
  });

  it("asks once more for a picture that does not load, then says so", async () => {
    await compare({ 1: picture, 2: picture });
    const fail = async () => {
      act(() => {
        document.querySelector(".split img")?.dispatchEvent(new Event("error"));
      });
      await settled();
    };
    await fail();
    expect(document.querySelector(".split")).not.toBeNull();
    await fail();
    expect(shown()).toContain(text("preview.broken"));
  });
});

describe("the storage map", () => {
  const address = `/jobs/1/large?${new URLSearchParams({ path: "D:/Office" }).toString()}`;

  it("is another way to see the list, and remembered", async () => {
    serveInvented();
    await open(address);
    expect(document.querySelector(".large-map")).toBeNull();
    await click(text("large.map"));
    const tiles = all<HTMLAnchorElement>("a.map-tile");
    expect(tiles[0]?.getAttribute("aria-label")).toMatch(/^Recordings, .*%/);
    // A click goes into the folder, the way back is above.
    await press(tiles[0]);
    await settled();
    expect(location.search).toContain("Recordings");
    expect(document.querySelector(".large-map")).not.toBeNull();
    clear();
    await open(address);
    expect(document.querySelector(".large-map")).not.toBeNull();
    await click(text("files.list"));
    expect(document.querySelector(".large-map")).toBeNull();
  });
});

describe("the look of a computer", () => {
  const save = () => all("dialog .actions button").at(-1);

  it("is stored: a group that is there already, a sign and a color", async () => {
    serveInvented({ groups: true });
    await open("/devices/4/settings");
    await click(text("look"));
    const field = document.querySelector<HTMLInputElement>("dialog input");
    if (!field) throw new Error("no field");
    type(field, " work ");
    // Each group is offered once.
    const offered = all("dialog button.chip").map(({ textContent }) => textContent);
    expect(new Set(offered).size).toBe(offered.length);
    expect(
      all('dialog button.chip[aria-pressed="true"]').map(({ textContent }) => textContent),
    ).toEqual(["Work"]);
    await click(text("look.icon.media"));
    await click(text("look.color.teal"));
    await press(save());
    await settled();
    expect(sent.at(-1)).toMatchObject({
      method: "PUT",
      path: "/devices/4/look",
      body: { group: "Work", icon: "media", color: "teal", position: -2 },
    });
    expect(document.querySelector("dialog")).toBeNull();
    expect(document.querySelector(".look-icon")?.getAttribute("data-color")).toBe("teal");
  });

  it("stays open with what was chosen when it cannot be stored", async () => {
    serveInvented({}, ({ path }) =>
      path === "/devices/1/look" ? problem(500, "internal") : undefined,
    );
    await open("/devices/1/settings");
    await click(text("look"));
    await click(text("look.group.family"));
    await press(save());
    expect(document.querySelector('dialog [role="alert"]')?.textContent).not.toBe("");
    expect(document.querySelector<HTMLInputElement>("dialog input")?.value).toBe(
      text("look.group.family"),
    );
  });
});

describe("the overview", () => {
  const headings = () => all(".group-head").map((one) => one.querySelector("span")?.textContent);
  const cardsShown = () => all(".device").map((one) => one.getAttribute("aria-label"));
  const view = () => click(text("files.view"));

  it("is as ever without groups", async () => {
    serveInvented();
    await open("/");
    expect(headings()).toEqual([]);
    expect(cardsShown()).toEqual(["Office PC", "Family laptop", "MacBook Air", "Home server"]);
    expect(document.querySelector(".look-icon")).toBeNull();
  });

  it("stands in groups that fold, also the next time", async () => {
    serveInvented({ groups: true });
    await open("/");
    expect(headings()).toEqual(["Work", "Home"]);
    expect(cardsShown()).toEqual(["Office PC", "MacBook Air", "Family laptop", "Home server"]);
    const [work] = all(".group-head button");
    await press(work);
    expect(work?.getAttribute("aria-expanded")).toBe("false");
    expect(cardsShown()).toEqual(["Family laptop", "Home server"]);
    clear();
    await open("/");
    expect(cardsShown()).toEqual(["Family laptop", "Home server"]);
  });

  it("is ordered with buttons that keep the focus, and stores only what changed", async () => {
    serveInvented({ groups: true });
    await open("/");
    await view();
    await click(text("arrange"));
    const down = () => named(text("arrange.down", { name: "Office PC" }));
    await press(down());
    expect(document.activeElement).toBe(down());
    expect(down().getAttribute("aria-disabled")).toBe("true");
    expect(document.querySelector('dialog [role="status"]')?.textContent).toBe(
      text("arrange.moved", { name: "Office PC", place: "2", all: "2" }),
    );
    expect(sent).toEqual([]);
    await click(text("save"));
    await settled();
    expect(sent.map(({ path }) => path)).toEqual(["/devices/3/look", "/devices/1/look"]);
    expect(cardsShown()).toEqual(["MacBook Air", "Office PC", "Family laptop", "Home server"]);
  });

  it("keeps the dialog open when the order cannot be stored", async () => {
    serveInvented({ groups: true }, ({ path }) =>
      path.endsWith("/look") ? problem(500, "internal") : undefined,
    );
    await open("/");
    await view();
    await click(text("arrange"));
    await press(named(text("arrange.down", { name: "Work" })));
    await click(text("save"));
    expect(sent).toHaveLength(1);
    expect(document.querySelector('dialog [role="alert"]')?.textContent).not.toBe("");
  });

  it("hides and orders cards, but never what has to be done", async () => {
    serveInvented({ alarms: true });
    await open("/");
    const problems = document.querySelector(".health")?.textContent ?? "";
    const main = () => document.querySelector("main")?.textContent ?? "";
    expect(problems).not.toBe("");
    expect(main()).toContain(text("stat.used"));
    await view();
    const boxes = all<HTMLInputElement>('dialog input[type="checkbox"]');
    expect(boxes.map(({ disabled }) => disabled)).toEqual([false, true, false]);
    await press(boxes[0]);
    await press(boxes[2]);
    await click(text("view.compact"));
    await click(text("close"));
    expect(main()).not.toContain(text("stat.used"));
    expect(document.querySelector(".health")?.textContent).toBe(problems);
    expect(all(".alarm").length).toBeGreaterThan(0);
    expect(all(".brief-jobs li").length).toBeGreaterThan(0);
    expect(shown()).not.toContain(text("run.start"));
    clear();
    await open("/");
    expect(main()).not.toContain(text("stat.used"));
    await view();
    await press(named(text("arrange.up", { name: text("devices") })));
    await click(text("view.reset"));
    await click(text("close"));
    expect(main()).toContain(text("stat.used"));
    expect(all(".brief-jobs")).toHaveLength(0);
  });

  it("offers members only what they have", async () => {
    serveInvented({ groups: true, members: true, as: "Mara" });
    await open("/");
    await view();
    expect(all('dialog input[type="checkbox"]')).toHaveLength(0);
    expect(all("dialog .view-arrange")).toHaveLength(0);
    await click(text("close"));
    const [device] = all<HTMLAnchorElement>(".device h3 a");
    clear();
    await open(device?.getAttribute("href") ?? "/devices/2");
    expect(all("button").some((one) => one.textContent === text("look"))).toBe(false);
    expect(asked.filter(({ status }) => status >= 400)).toEqual([]);
  });
});
