// Files out of the image of a disk: what the server really answers (image_files.rs), and what is
// said when it refuses.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import disk from "../../crates/hangar-backup-protocol/src/disk.rs?raw";
import server from "../../server/src/http/admin/image_files.rs?raw";
import { ERROR_CODES, fetchRuns } from "./api";
import { UNREADABLE } from "./disks";
import { SnapshotPage } from "./SnapshotPage";
import { asked, clear, click, problem, serveInvented, settle, show, shown } from "./testing";
import { text } from "./text";

const IMAGE = /^\/snapshots\/\d+\/image\//;

/** What the browser was told to load. */
let loaded: string[] = [];

beforeEach(() => {
  history.replaceState(null, "", "/");
  loaded = [];
  // The browser takes a link that nobody held back.
  document.addEventListener("click", take);
});
afterEach(() => {
  document.removeEventListener("click", take);
  clear();
});
function take(event: MouseEvent) {
  const link = event.target instanceof Element ? event.target.closest("a[download]") : null;
  if (!link || event.defaultPrevented) return;
  event.preventDefault();
  loaded.push(link.getAttribute("href") ?? "");
}

/** The newest backup of the whole disk. */
async function diskRun(): Promise<number> {
  const runs = await fetchRuns({ job: 6, before: null });
  const newest = runs.ok ? runs.value[0] : undefined;
  if (!newest) throw new Error("no backup of a disk");
  return newest.id;
}

type Answering = (path: string) => Response | undefined;

/** A page of the image; `answer` may answer its questions instead of the invented server. */
async function open(partition: number | null, path: string | null, answer?: Answering) {
  serveInvented({ disks: true }, (request) =>
    IMAGE.test(request.path) ? answer?.(request.path) : undefined,
  );
  await show(<SnapshotPage id={await diskRun()} path={path} partition={partition} />);
  await settle();
}

const PARTITION = { number: 0, bytes: 5_000_000, file_system: "NTFS", label: null, readable: true };
const ENTRY = { kind: "file", size: 10, modified_ms: 1_700_000_000_000 };
const names = () => [...document.querySelectorAll(".entry-name > :first-child")].map(textOf);
const textOf = (element: Element) => element.textContent;
const alerts = () => [...document.querySelectorAll("[role=alert]")].map(textOf).join(" ").trim();

async function press(label: string) {
  const link = document.querySelector<HTMLElement>(`a[aria-label="${label}"]`);
  if (!link) throw new Error(`nothing to load: ${label}`);
  act(() => {
    link.click();
  });
  await settle();
}

it("has a text for every reason and code of the server", () => {
  const body = /pub enum ImageUnreadable \{([^}]*)\}/.exec(disk)?.[1] ?? "";
  const reasons = [...body.matchAll(/^ {4}(\w+),$/gm)].map(([, name = ""]) => name.toLowerCase());
  expect([...UNREADABLE]).toEqual(reasons);
  const codes = [...server.matchAll(/"((?:image|not)_[a-z]+)"/g)].map(([, code = ""]) => code);
  expect(codes).toContain("image_limit");
  for (const code of [...codes, "query", "busy", "http_version", "damaged"]) {
    expect(ERROR_CODES).toContain(code);
  }
});

describe("the partitions", () => {
  it("are the whole drive when the image has no table of them", async () => {
    const answer: Answering = (path) =>
      path.endsWith("/partitions")
        ? Response.json({ partitions: [PARTITION] })
        : Response.json({ entries: [{ ...ENTRY, name: "a.txt" }], next: null });
    await open(null, null, answer);
    const link = document.querySelector<HTMLAnchorElement>(".entries a");
    expect(link?.textContent).toBe(text("disk.partition.only"));
    expect(link?.getAttribute("href")).toMatch(/\?partition=0$/);
    clear();
    await open(0, null, answer);
    expect(names()).toEqual(["a.txt"]);
    expect(document.querySelector(".crumbs [aria-current]")?.textContent).toBe(
      text("disk.partition.only"),
    );
    await press(text("browse.download", { name: "a.txt" }));
    await vi.waitFor(() => {
      expect(loaded).toHaveLength(1);
    });
    expect(loaded[0]).toMatch(/\/image\/file\?partition=0&path=a\.txt&ticket=demo-\d+$/);
  });

  it("say why one of them stays closed", async () => {
    const closed = (number: number, file_system: string | null) => ({
      ...PARTITION,
      number,
      bytes: 1_000_000 * (10 - number),
      file_system,
      readable: false,
    });
    const partitions = ["BitLocker", "LUKS", "ext4", null, "NTFS"].map((name, at) =>
      closed(at + 1, name),
    );
    await open(null, null, () => Response.json({ partitions }));
    const said = [...document.querySelectorAll(".entries small")].map(textOf);
    const reasons = ["encrypted", "encrypted", "ntfs", "ntfs", "closed"] as const;
    expect(said).toHaveLength(reasons.length);
    for (const [at, reason] of reasons.entries()) {
      expect(said[at]).toContain(text(`disk.partition.${reason}`));
    }
    expect(document.querySelector(".entries a")).toBeNull();
  });

  it("tell of damage in the store and can be asked for again", async () => {
    let damaged = true;
    await open(null, null, () => (damaged ? problem(410, "damaged") : undefined));
    expect(alerts()).toContain(text("error.damaged"));
    damaged = false;
    await click(text("retry"));
    expect(names()).toContain("Windows");
  });
});

describe("a folder", () => {
  it("goes on where the server says, and starts again when it cannot", async () => {
    const cursors: (string | null)[] = [];
    let broken = true;
    const answer: Answering = (path) => {
      if (!path.includes("/entries")) return undefined;
      const cursor = new URLSearchParams(path.split("?")[1]).get("cursor");
      cursors.push(cursor);
      if (cursor === null)
        return Response.json({ entries: [{ ...ENTRY, name: "1" }], next: "1000" });
      return broken
        ? problem(422, "query")
        : Response.json({ entries: [{ ...ENTRY, name: "2" }], next: null });
    };
    await open(3, null, answer);
    await click(text("more"));
    expect(cursors).toEqual([null, "1000"]);
    expect(alerts()).toContain(text("disk.list.broken"));
    // The text of this code elsewhere is about searching.
    expect(shown()).not.toContain(text("error.query"));
    broken = false;
    await click(text("retry"));
    expect(alerts()).toBe("");
    await click(text("more"));
    expect(cursors).toEqual([null, "1000", null, "1000"]);
    expect(names()).toEqual(["1", "2"]);
  });

  it.each([
    [409, "image_limit"],
    [409, "image_damaged"],
    [409, "image_unsupported"],
    [409, "image_link"],
    [410, "damaged"],
  ] as const)("says why it cannot be opened: %i %s", async (status, code) => {
    await open(3, "Users", (path) =>
      path.includes("/entries") ? problem(status, code) : undefined,
    );
    expect(alerts()).toBe(`${text(`error.${code}`)}${text("retry")}`);
  });

  it("is not there when its path is none", async () => {
    await open(3, "x", (path) => (path.includes("/entries") ? problem(422, "query") : undefined));
    expect(alerts()).toContain(text("browse.missing"));
  });

  it("names the reason of every entry that cannot be read, and offers no download", async () => {
    const entries = UNREADABLE.map((unreadable) => ({ ...ENTRY, name: unreadable, unreadable }));
    await open(3, null, (path) =>
      path.includes("/entries") ? Response.json({ entries, next: null }) : undefined,
    );
    const said = [...document.querySelectorAll(".entry-closed")].map(textOf);
    expect(said).toEqual(UNREADABLE.map((why) => text(`disk.entry.${why}`)));
    expect(document.querySelectorAll(".entries a")).toHaveLength(0);
  });
});

describe("a download", () => {
  const FILE = text("browse.download", { name: "win.ini" });
  const ZIP = text("zip.of", { name: "Fonts" });

  it("goes to the browser once the server would send it, with the clock of the reader", async () => {
    vi.spyOn(Date.prototype, "getTimezoneOffset").mockReturnValue(-330);
    await open(3, "Windows");
    await press(ZIP);
    expect(asked.at(-1)).toMatchObject({ status: 200 });
    await vi.waitFor(() => {
      expect(loaded).toHaveLength(1);
    });
    await settle();
    expect(loaded[0]).toMatch(
      /^\/api\/v1\/snapshots\/\d+\/image\/zip\?partition=3&path=Windows%2FFonts&offset_minutes=330&ticket=demo-\d+$/,
    );
    // Asked once, loaded once, and nothing is left standing there.
    expect(asked.filter(({ path }) => path.includes("/image/zip"))).toHaveLength(1);
    expect(document.querySelector(".entries [role=status], .entries [role=alert]")).toBeNull();
    vi.restoreAllMocks();
  });

  it("says when to try again while too many are running", async () => {
    let busy = true;
    await open(3, "Windows", (path) =>
      busy && path.includes("/image/file")
        ? Response.json({ code: "busy" }, { status: 503, headers: { "retry-after": "30" } })
        : undefined,
    );
    await press(FILE);
    const when = new Intl.RelativeTimeFormat("en").format(30, "second");
    expect(alerts()).toBe(text("error.busy.after", { when }));
    expect(loaded).toEqual([]);
    busy = false;
    await press(FILE);
    await vi.waitFor(() => {
      expect(loaded).toHaveLength(1);
    });
    await settle();
    expect(alerts()).toBe("");
  });

  it.each([
    [505, "http_version", ZIP],
    [410, "damaged", ZIP],
    [409, "image_compressed", FILE],
    [409, "image_encrypted", FILE],
    [404, "not_found", FILE],
  ] as const)("says why there is none: %i %s", async (status, code, label) => {
    await open(3, "Windows", (path) =>
      /\/image\/(file|zip)/.test(path) ? problem(status, code) : undefined,
    );
    await press(label);
    expect(alerts()).toBe(text(`error.${code}`));
    expect(loaded).toEqual([]);
  });

  it("says it for the whole folder as well", async () => {
    await open(3, "Windows", (path) =>
      path.includes("/image/zip") ? problem(505, "http_version") : undefined,
    );
    await click(text("zip.this"));
    expect(document.querySelector(".folder-tools [role=alert]")?.textContent).toBe(
      text("error.http_version"),
    );
  });
});

it("is refused by the invented server as by the real one", async () => {
  serveInvented({ disks: true });
  const base = `/api/v1/snapshots/${String(await diskRun())}/image`;
  const status = async (path: string) => {
    const answer = await fetch(`${base}/${path}`);
    const body: unknown = answer.ok ? null : await answer.json();
    return [answer.status, body];
  };
  expect(await status("entries?partition=9")).toEqual([404, { code: "not_found" }]);
  expect(await status("entries?partition=1")).toEqual([409, { code: "image_unsupported" }]);
  expect(await status("entries?partition=3&cursor=x")).toEqual([422, { code: "query" }]);
  expect(await status("entries?partition=3&path=Windows/win.ini")).toEqual([
    404,
    { code: "not_found" },
  ]);
  expect(await status("file?partition=3&path=Users/Office/Private.key")).toEqual([
    409,
    { code: "image_encrypted" },
  ]);
  expect(await status("file?partition=3&path=Windows")).toEqual([404, { code: "not_found" }]);
  expect(await status("zip?partition=3&path=/Windows")).toEqual([200, null]);
});
