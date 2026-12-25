// Downloads out of file backups: the server is asked before the browser loads, and a refusal is
// said with its reason wherever a file or a ZIP can be had.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { tryDownload } from "./api";
import { ChangesPage } from "./ChangesPage";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { zipAddress } from "./ease";
import { SnapshotPage } from "./SnapshotPage";
import { asked, clear, click, pick, sent, serveInvented, settle, show } from "./testing";
import { text } from "./text";
import { VersionsPage } from "./VersionsPage";

/** Always the same day, so that every backup keeps its number. */
const NOW = 1_797_508_800;
const FOLDER = "D:/Office";
const BUDGET = "Budget 2027.xlsx";
const DOWNLOAD = /^\/snapshots\/\d+\/(file|zip)\?/;

/** What the browser was told to load. */
let loaded: string[] = [];
function take(event: MouseEvent) {
  const link = event.target instanceof Element ? event.target.closest("a[download]") : null;
  if (!link || event.defaultPrevented) return;
  event.preventDefault();
  loaded.push(link.getAttribute("href") ?? "");
}

beforeEach(() => {
  history.replaceState(null, "", "/");
  loaded = [];
  document.addEventListener("click", take);
});
afterEach(() => {
  document.removeEventListener("click", take);
  vi.useRealTimers();
  clear();
});

/** What the page puts behind an address that the browser loads. */
const TICKET = /&ticket=demo-\d+$/;

/** A refusal as the server sends it to a HEAD: no body, the code in a header. */
const refusal = (status: number, code: string, more: Record<string, string> = {}) =>
  new Response(null, { status, headers: { "x-error-code": code, ...more } });

function invented(refuse: () => Response | undefined = () => undefined, as?: string) {
  serveInvented(
    { clock: () => NOW, offsetMinutes: 60, members: true, ...(as !== undefined && { as }) },
    ({ path }) => (DOWNLOAD.test(path) ? refuse() : undefined),
  );
}

const anyPath: unknown = expect.stringMatching(DOWNLOAD);
const alerts = () =>
  [...document.querySelectorAll("[role=alert]")]
    .map(({ textContent }) => textContent)
    .join("")
    .trim();

async function press(selector: string) {
  const link = document.querySelector<HTMLElement>(selector);
  if (!link) throw new Error(`nothing to load: ${selector}`);
  act(() => {
    link.click();
  });
  await settle();
}

const file = () => press(`a[aria-label="${text("browse.download", { name: BUDGET })}"]`);
const folder = <SnapshotPage id={348} path={FOLDER} />;

const PLACES = [
  { name: "a file of a folder", page: folder, open: file },
  {
    name: "a folder in it as a ZIP",
    page: folder,
    open: () => press(`a[aria-label="${text("zip.of", { name: "Contracts" })}"]`),
  },
  { name: "the open folder as a ZIP", page: folder, open: () => click(text("zip.this")) },
  {
    name: "the file that is looked at",
    page: folder,
    open: async () => {
      await click(BUDGET);
      await press("dialog a[download]");
    },
  },
  {
    name: "the only file that is chosen",
    page: folder,
    open: async () => {
      await pick(BUDGET);
      await press(".chosen-bar button:last-of-type");
      await press(".restore-what a[download]");
    },
  },
  {
    name: "an earlier version",
    page: <VersionsPage id={1} path={`${FOLDER}/${BUDGET}`} />,
    open: () => press(".versions a[download]"),
  },
  {
    name: "a file that changed",
    page: <ChangesPage id={348} since={null} />,
    open: () => press(".entries a[download]"),
  },
  {
    name: "a file that was found",
    page: <DeviceSearchPage id={1} query="Budget" />,
    open: () => press(".entries a[download]"),
  },
] as const;

describe.each(PLACES)("$name", ({ page, open }) => {
  it("is asked for once and then loaded once", async () => {
    invented();
    await show(page);
    await open();
    const questions = asked.filter(({ path }) => DOWNLOAD.test(path));
    expect(questions).toEqual([{ method: "HEAD", path: anyPath, status: 200 }]);
    expect(loaded).toEqual([expect.stringMatching(TICKET)]);
    expect(loaded[0]?.replace(TICKET, "")).toBe(`/api/v1${questions[0]?.path ?? ""}`);
    // It is good for one time: the page does not keep it.
    expect(document.body.innerHTML).not.toContain("ticket=");
    expect(alerts()).toBe("");
    // Looking whether it can be had changes nothing.
    expect(sent).toEqual([]);
  });

  it("says why there is none, until it works again", async () => {
    let refused = true;
    invented(() => (refused ? refusal(410, "damaged") : undefined));
    await show(page);
    await open();
    expect(alerts()).toBe(text("error.damaged"));
    expect(loaded).toEqual([]);
    refused = false;
    const link = document.querySelector("[role=alert].error")?.closest("li, .folder-tools, dialog");
    act(() => {
      link?.querySelector<HTMLElement>("a[download]")?.click();
    });
    await settle();
    expect(alerts()).toBe("");
    expect(loaded).toHaveLength(1);
  });
});

it.each([
  ["busy", 503],
  ["http_version", 505],
  ["not_found", 404],
  ["content", 409],
] as const)("says %s in words", async (code, status) => {
  invented(() => refusal(status, code));
  await show(folder);
  await click(text("zip.this"));
  expect(alerts()).toBe(text(`error.${code}`));
});

it("says when to try again while too many are running", async () => {
  invented(() => refusal(503, "busy", { "retry-after": "30" }));
  await show(folder);
  await click(text("zip.this"));
  const when = new Intl.RelativeTimeFormat("en").format(30, "second");
  expect(alerts()).toBe(text("error.busy.after", { when }));
});

it("says that it waits only when the answer takes long, and does not ask twice", async () => {
  invented();
  await show(folder);
  const usual = fetch;
  let questions = 0;
  let answer: () => void = () => undefined;
  const late = new Promise<void>((resolve) => {
    answer = resolve;
  });
  vi.stubGlobal("fetch", async (address: string, init?: RequestInit) => {
    questions += 1;
    await late;
    return usual(address, init);
  });
  const waiting = () => document.querySelector(".folder-tools [role=status]");
  await click(text("zip.this"));
  expect(waiting()).toBeNull();
  await vi.waitFor(() => {
    expect(waiting()?.textContent).toBe(text("loading"));
  });
  await click(text("zip.this"));
  expect(questions).toBe(1);
  answer();
  await settle();
  // Whether it can be had, and the ticket.
  expect(questions).toBe(2);
  await settle();
  expect(waiting()).toBeNull();
  expect(loaded).toHaveLength(1);
});

describe("a question that takes long", () => {
  /** The signal of every question; none is ever answered. */
  const never = () => {
    const signals: (AbortSignal | null | undefined)[] = [];
    vi.stubGlobal("fetch", (_: string, init?: RequestInit) => {
      signals.push(init?.signal);
      return new Promise<Response>((_answer, refuse) => {
        init?.signal?.addEventListener("abort", () => {
          refuse(new DOMException("", "AbortError"));
        });
      });
    });
    return signals;
  };
  const waits = () => document.querySelector(".waits");

  it("can be cancelled and asked again", async () => {
    invented();
    await show(folder);
    const signals = never();
    await file();
    await vi.waitFor(() => {
      expect(waits()).not.toBeNull();
    });
    await press(".waits button");
    expect(signals.map((one) => one?.aborted)).toEqual([true]);
    expect(waits()).toBeNull();
    expect(alerts()).toBe("");
    expect(document.activeElement?.getAttribute("download")).toBe(BUDGET);
    await file();
    expect(signals.map((one) => one?.aborted)).toEqual([true, false]);
    expect(loaded).toEqual([]);
  });

  it("ends with the page, and with the file that was looked at", async () => {
    invented();
    await show(folder);
    await click(BUDGET);
    const signals = never();
    await press("dialog a[download]");
    await press(`dialog button[aria-label="${text("preview.after")}"]`);
    expect(signals[0]?.aborted).toBe(true);
    await press("dialog a[download]");
    clear();
    const questions = signals.filter((one) => one);
    expect(questions.every((one) => one?.aborted)).toBe(true);
    expect(questions).toHaveLength(2);
  });
});

it("forgets the reason of one file when another one is looked at", async () => {
  invented(() => refusal(410, "damaged"));
  await show(folder);
  await click(BUDGET);
  await press("dialog a[download]");
  expect(alerts()).toBe(text("error.damaged"));
  await press(`dialog button[aria-label="${text("preview.after")}"]`);
  await press(`dialog button[aria-label="${text("preview.before")}"]`);
  expect(alerts()).toBe("");
});

it("works for a member as well", async () => {
  invented(undefined, "Mara");
  expect(await tryDownload(zipAddress(348, FOLDER))).toMatchObject({ ok: true });
});

it("is refused by the invented server as by the real one", async () => {
  invented();
  const codes = async (path: string) => {
    const answer = await fetch(`/api/v1/snapshots/${path}`, { method: "HEAD" });
    return [answer.status, answer.headers.get("x-error-code"), await answer.text()];
  };
  expect(await codes(`348/file?path=${FOLDER}/${BUDGET}`)).toEqual([200, null, ""]);
  expect(await codes(`348/file?path=${FOLDER}`)).toEqual([404, "not_found", ""]);
  expect(await codes("348/zip")).toEqual([200, null, ""]);
  expect(await codes("348/zip?path=D:/None")).toEqual([404, "not_found", ""]);
  expect(await codes("999999/zip")).toEqual([404, "not_found", ""]);
});
