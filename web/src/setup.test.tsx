// Setting up with ease (ADR 0007 part B): templates, what is not backed up, large folders, backing
// up when a drive is connected and the guide to scripts, against the invented server.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NEW_JOB } from "./api";
import { DevicePage } from "./DevicePage";
import { templateCommand } from "./HookGuide";
import { EditJob, NewJob } from "./JobForm";
import { LargePage } from "./LargePage";
import { linesOf, withUsual } from "./leaveOut";
import { isPaused } from "./JobRow";
import { largeAddress, newJobAddress, parseRoute } from "./router";
import { JobPage } from "./Runs";
import { SuggestedFolders } from "./SuggestedFolders";
import {
  driveName,
  excludesFor,
  folderName,
  hoursOf,
  patternFor,
  startingDrive,
  suggestedName,
  usualPaths,
  type KnownFolder,
  type Suggestions,
} from "./suggestions";
import { clear, DEVICE, problem, sent, serveInvented, settle, show, shown, type } from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(() => {
  vi.useRealTimers();
  clear();
});

const HOME = "C:/Users/Alex";
const USUALLY = linesOf(withUsual("", "windows"));
const CHROME = `${HOME}/AppData/Local/Google/Chrome/User Data`;

const buttons = (label: string) =>
  [...document.querySelectorAll("button")].filter(
    (one) => (one.getAttribute("aria-label") ?? one.textContent) === label,
  );
async function press(label: string) {
  const [button] = buttons(label);
  if (!button) throw new Error(`nothing to press: ${label}`);
  act(() => {
    button.click();
  });
  await settle();
}
const box = (label: string) => {
  const found = [...document.querySelectorAll("label.choice")].find((one) =>
    one.querySelector("span")?.textContent.startsWith(label),
  );
  const input = found?.querySelector("input");
  if (!input) throw new Error(`no box ${label}`);
  return input;
};
async function tick(label: string) {
  act(() => {
    box(label).click();
  });
  await settle();
}
/** The first job as the server tells it. */
async function firstJob(): Promise<object> {
  const jobs: unknown = await (await fetch("/api/v1/jobs")).json();
  const job: unknown = Array.isArray(jobs) ? jobs[0] : null;
  if (typeof job !== "object" || job === null) throw new Error("no job");
  return job;
}
const having = (pattern: string): unknown => expect.arrayContaining([pattern]);
const lacking = (pattern: string): unknown => expect.not.arrayContaining([pattern]);
const nameField = () => {
  const input = document.querySelector<HTMLInputElement>('input[maxlength="100"]');
  if (!input) throw new Error("no name");
  return input;
};
const folder = (kind: KnownFolder["kind"], path: string, more: object = {}): KnownFolder => ({
  kind,
  path,
  user: "Alex",
  exclude: [],
  covered: false,
  hidden: false,
  ...more,
});
const KNOWN: Suggestions = {
  seenMs: 1,
  folders: [
    folder("documents", "C:/Users/Alex/Documents"),
    folder("pictures", "C:/Users/Alex/Pictures", { covered: true }),
    folder("desktop", "C:/Users/Alex/Desktop", { hidden: true }),
    folder("browser", CHROME, { exclude: ["a/**/Cache"] }),
  ],
  drives: [],
};
const drive = (path: string, volume: string | null, system = false) => ({
  path,
  volume,
  system,
  label: null,
  removable: true,
  size: 2,
  free: 1,
  covered: false,
  hidden: false,
});

describe("what a job makes of the folders of a device", () => {
  it("proposes what is usual and not backed up yet", () => {
    expect(usualPaths(KNOWN, () => false)).toEqual(["C:/Users/Alex/Documents"]);
    expect(usualPaths(KNOWN, () => true)).toEqual([]);
    expect(usualPaths(null, () => false)).toEqual([]);
  });

  it("finds a name", () => {
    const name = (...paths: string[]) => suggestedName(paths, KNOWN, "windows");
    expect(name()).toBe("");
    expect(name("C:/Users/Alex/Documents")).toBe(text("place.documents"));
    expect(name("C:/Users/Alex/Documents", CHROME)).toBe(text("place.several"));
    expect(name("D:/Office", "C:/Users/Alex/Documents")).toBe("Office");
    expect(name(CHROME)).toBe(text("place.browser.name"));
    const two = { ...KNOWN, folders: [...KNOWN.folders, folder("music", "x", { user: "Mia" })] };
    expect(suggestedName(["x"], two, "windows")).toBe("Music (Mia)");
  });

  it("shows where a sign in the name of a person or a drive turns the text around", () => {
    const turned = folder("music", "x", { user: "M\u202eia" });
    const two = { ...KNOWN, folders: [...KNOWN.folders, turned] };
    expect(folderName(turned, two.folders)).toBe("Music (M\ufffdia)");
    const usb = { ...drive("E:", "u"), label: "St\u202eick" };
    expect(driveName(usb, "windows")).toBe("St\ufffdick (E:\\)");
    expect(suggestedName(["E:"], { ...KNOWN, drives: [usb] }, "windows")).toBe("St\ufffdick");
  });

  it("brings the patterns of a folder along and takes only them away again", () => {
    const typed = "*.tmp";
    const with_ = excludesFor(typed, [], [CHROME], KNOWN);
    expect(with_).toBe("*.tmp\na/**/Cache");
    expect(excludesFor(with_, [CHROME], [], KNOWN)).toBe("*.tmp");
    expect(excludesFor("half\n", [], ["D:/x"], KNOWN)).toBe("half\n");
  });

  it("finds the drive that all folders lie on", () => {
    const drives = [drive("/", "root", true), drive("/mnt/usb", "u"), drive("/mnt/usb2", null)];
    const known = { ...KNOWN, drives };
    expect(startingDrive(["/mnt/usb/a", "/mnt/usb"], known)?.volume).toBe("u");
    expect(startingDrive(["/mnt/usb/a", "/home/a"], known)).toBeNull();
    expect(startingDrive(["/home/a"], known)).toBeNull();
    expect(startingDrive(["/mnt/usb2/a"], known)).toBeNull();
    expect(startingDrive([], known)).toBeNull();
  });

  it("takes only hours the server takes", () => {
    expect(["1", " 12 ", "720"].map(hoursOf)).toEqual([1, 12, 720]);
    expect(["", "0", "721", "1.5", "-1", "1e2"].map(hoursOf)).toEqual(
      Array.from({ length: 6 }, () => null),
    );
  });

  it("makes a pattern for just one folder, or none", () => {
    expect(patternFor("C:/a [1] {b}")).toBe("C:/a [1] {b}");
    for (const path of ["/a*b", "/a?", "/a ", "/a\nb"]) expect(patternFor(path)).toBeNull();
  });

  it("keeps folders in an address", () => {
    const paths = ["C:/a & b", "D:/50% #1"];
    expect(parseRoute(newJobAddress(4, paths))).toEqual({ page: "new_job", id: 4, paths });
    expect(parseRoute("/devices/4/new-job")).toEqual({ page: "new_job", id: 4, paths: [] });
    expect(parseRoute(largeAddress(4, "C:/a & b"))).toEqual({
      page: "large",
      id: 4,
      path: "C:/a & b",
    });
    expect(parseRoute(largeAddress(4, null))).toEqual({ page: "large", id: 4, path: null });
  });
});

describe("a new job", () => {
  const made = () => sent.find(({ path }) => /^\/devices\/\d+\/jobs$/.test(path))?.body;

  it("is there with one more click", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} />);
    await settle();
    expect(shown()).toContain(text("suggest.title"));
    expect(box(text("place.browser")).checked).toBe(false);
    await press(text("job.create"));
    expect(made()).toMatchObject({
      name: text("place.several"),
      paths: [`${HOME}/Documents`, `${HOME}/Pictures`, `${HOME}/Desktop`],
      // What comes back by itself is left out from the start.
      excludes: USUALLY,
      schedules: NEW_JOB.schedules,
    });
  });

  it("leaves out what a browser does not need, and follows with the name", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} />);
    await settle();
    for (const kind of ["documents", "pictures", "desktop", "browser"] as const) {
      await tick(text(`place.${kind}`));
    }
    expect(nameField().value).toBe(text("place.browser.name"));
    await press(text("job.create"));
    expect(made()).toMatchObject({
      paths: [CHROME],
      excludes: [...USUALLY, `${CHROME}/**/Cache`, `${CHROME}/**/Code Cache`],
    });
  });

  it("starts with the folder somebody came for", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} paths={["E:"]} />);
    await settle();
    expect(box(text("place.documents")).checked).toBe(false);
    expect(document.querySelector(".paths")?.textContent).toContain("E:\\");
    expect(nameField().value).toBe("Travel disk");
  });

  it("keeps what was changed when the computer answers late", async () => {
    let answer: (() => void) | undefined;
    serveInvented();
    const usual = fetch;
    vi.stubGlobal("fetch", async (address: string, init?: RequestInit) => {
      if (address.endsWith("/suggestions")) {
        if (init?.method !== "POST") return problem(404, "never");
        await new Promise<void>((resolve) => {
          answer = resolve;
        });
      }
      return usual(address, init);
    });
    await show(<NewJob deviceId={1} />);
    await settle();
    expect(shown()).toContain(text("suggest.looking"));
    expect(document.querySelector(".error")).toBeNull();
    type(nameField(), "Mine");
    answer?.();
    await settle();
    expect(shown()).not.toContain(text("suggest.looking"));
    expect(box(text("place.documents")).checked).toBe(false);
    expect(nameField().value).toBe("Mine");
  });

  it("goes the usual way when the computer does not answer or is too old", async () => {
    for (const status of ["silent", "unsupported"]) {
      serveInvented({}, ({ path, method }) =>
        path.endsWith("/suggestions")
          ? method === "POST"
            ? problem(status === "silent" ? 504 : 409, status)
            : problem(404, "never")
          : undefined,
      );
      await show(<NewJob deviceId={1} />);
      await settle();
      expect(shown()).toContain(text("job.paths.none"));
      expect(document.querySelector(".error")).toBeNull();
      expect(buttons(text("job.paths.choose"))).toHaveLength(1);
      clear();
    }
  });

  it("leaves a job that exists as it is", async () => {
    serveInvented();
    await show(<EditJob id={1} />);
    await settle();
    expect(document.querySelector(".suggested")).toBeNull();
    expect(document.querySelector(".paths")?.textContent).toContain("D:\\Office");
    expect(nameField().value).toBe("Documents");
  });

  it("shows the folders of each person, and what is backed up already", async () => {
    serveInvented({}, ({ path }) =>
      path === "/devices"
        ? Response.json([{ ...DEVICE, id: 2, online: true, can_folders: true }])
        : undefined,
    );
    await show(<NewJob deviceId={2} />);
    await settle();
    const people = [...document.querySelectorAll(".suggested h3")].map((one) => one.textContent);
    expect(people).toEqual(["Family", "Mia"]);
    const first = document.querySelector(".suggested .choice");
    expect(first?.textContent).toContain(text("suggest.covered"));
    expect(first?.querySelector("input")?.checked).toBe(false);
  });
});

describe("the folders to choose", () => {
  it("say what is left out of them and which job waits for them", async () => {
    const folders = [
      folder("documents", `${HOME}/Documents`),
      folder("browser", CHROME, { exclude: ["a/**/Cache"], user: "M\u202eia" }),
    ];
    await show(
      <SuggestedFolders
        folders={folders}
        platform="windows"
        jobs={[{ ...NEW_JOB, id: 1, deviceId: 1, name: "Old", enabled: false, paths: [HOME] }]}
        paths={[]}
        change={() => undefined}
      />,
    );
    const choices = [...document.querySelectorAll(".choice")].map((one) => one.textContent);
    expect(choices[0]).toContain(text("unprotected.paused", { name: "Old" }));
    expect(choices[0]).not.toContain(text("suggest.without"));
    expect(choices[1]).toContain(text("suggest.without"));
    expect([...document.querySelectorAll("h3")].map((one) => one.textContent)).toEqual([
      "Alex",
      "M\ufffdia",
    ]);
  });
});

/** The first job as told, the others gone. */
async function withJob(
  change: object,
  first: Parameters<typeof serveInvented>[1] = () => undefined,
) {
  serveInvented();
  const job = { ...(await firstJob()), ...change };
  serveInvented({}, (request) =>
    request.path === "/jobs" ? Response.json([job]) : first(request),
  );
}

describe("what is not backed up yet", () => {
  const card = () => document.querySelector(".unprotected");
  const open = () =>
    [...(card()?.querySelectorAll(":scope > .spots li .spot-name") ?? [])].map(
      (one) => one.firstChild?.textContent,
    );

  it("is a calm hint with a way to a job", async () => {
    serveInvented();
    await show(<DevicePage id={1} />);
    expect(open()).toHaveLength(4);
    expect(card()?.querySelector("[role=alert]")?.textContent).toBe("");
    const link = card()?.querySelector("a");
    expect(link?.getAttribute("href")).toBe(newJobAddress(1, [`${HOME}/Documents`]));
    await press(text("more"));
    expect(open()).toEqual([
      text("place.documents"),
      text("place.pictures"),
      text("place.desktop"),
      text("place.browser"),
      text("place.saved_games"),
      "Data (D:\\)",
      "Travel disk (E:\\)",
    ]);
    expect(card()?.textContent).toContain(text("unprotected.part"));
  });

  it.each([
    [undefined, "unprotected.paused"],
    ["restoring", "unprotected.held"],
    ["restore_failed", "unprotected.held"],
  ] as const)("names the job that is off for now, held: %s", async (held, says) => {
    await withJob({ paths: [HOME], excludes: ["Pictures"], enabled: false, held });
    await show(<DevicePage id={1} />);
    const [documents, pictures] = [...(card()?.querySelectorAll(".spots li") ?? [])];
    expect(documents?.textContent).toContain(text(says, { name: "Documents" }));
    expect(documents?.querySelector("a")?.getAttribute("href")).toBe("/jobs/1");
    expect(documents?.textContent).not.toContain(text("unprotected.take"));
    // It leaves this one out, so it does need a job.
    expect(pictures?.querySelector("a")?.getAttribute("href")).toContain("new-job");
    expect(card()?.textContent).toContain(text("unprotected.hint"));
  });

  it("does not propose a second job for them", async () => {
    await withJob({ paths: [`${HOME}/Documents`], excludes: [], enabled: false });
    await show(<NewJob deviceId={1} />);
    await settle();
    expect(box(text("place.pictures")).checked).toBe(true);
    expect(box(text("place.documents")).checked).toBe(false);
  });

  it("stays true beside an image", async () => {
    await withJob({ paths: [], excludes: [], enabled: false, image: { source: "C:" } });
    await show(<DevicePage id={1} />);
    expect(card()?.textContent).toContain(text("unprotected.hint.image"));
    expect(card()?.textContent).toContain(text("unprotected.take"));
  });

  it("goes away when nobody wants to hear of it, and comes back", async () => {
    serveInvented();
    await show(<DevicePage id={1} />);
    await press(`${text("unprotected.hide")}: ${text("place.documents")}`);
    await press(`${text("unprotected.hide")}: ${text("place.pictures")}`);
    const hides = () => sent.filter(({ path }) => path.endsWith("/hidden")).map(({ body }) => body);
    expect(hides()).toEqual([{ hide: [`${HOME}/Documents`] }, { hide: [`${HOME}/Pictures`] }]);
    expect(open()).not.toContain(text("place.documents"));
    expect(document.activeElement?.textContent).toBe(
      text("unprotected.hidden", { name: text("place.pictures") }),
    );
    expect(card()?.textContent).toContain(text("unprotected.hidden.count", { count: 2 }));
    await press(`${text("unprotected.show")}: ${text("place.documents")}`);
    expect(hides().at(-1)).toEqual({ show: [`${HOME}/Documents`] });
    expect(open()).toContain(text("place.documents"));
  });

  it("is not there when the computer never said anything", async () => {
    serveInvented({}, ({ path }) =>
      path.endsWith("/suggestions") ? problem(404, "never") : undefined,
    );
    await show(<DevicePage id={1} />);
    expect(card()).toBeNull();
    expect(document.querySelector(".error")).toBeNull();
  });
});

describe("large folders", () => {
  const rows = () => [...document.querySelectorAll(".large li")];

  it("start inside the only folder and lead further in", async () => {
    serveInvented();
    await show(<LargePage id={1} path={null} />);
    expect(rows().length).toBeGreaterThan(1);
    const [first] = rows();
    expect(first?.querySelector("a")?.getAttribute("href")).toMatch(/^\/jobs\/1\/large\?path=/);
    expect(document.querySelector(".crumbs [aria-current]")?.textContent).toBe("Documents");
  });

  const answers =
    (answer: (path: string | null) => Response) =>
    ({ path }: { path: string }) =>
      path.startsWith("/jobs/1/large")
        ? answer(new URL(path, "http://x").searchParams.get("path"))
        : undefined;
  const list = (path: string) =>
    Response.json({
      snapshot_id: 1,
      items: [{ path, is_folder: true, bytes: 5, files: 1 }],
      total_bytes: 5,
    });

  it.each(["Recordings", "D:/Office/*"])("say that the pattern %s leaves it out", async (rule) => {
    const path = "D:/Office/Recordings";
    await withJob(
      { excludes: [path, rule] },
      answers(() => list(path)),
    );
    await show(<LargePage id={1} path={null} />);
    expect(rows()[0]?.textContent).toContain(text("large.pattern"));
    expect(rows()[0]?.querySelector("button")).toBeNull();
    expect(rows()[0]?.querySelector("a.button")?.getAttribute("href")).toBe("/jobs/1/edit");
  });

  it("promise nothing when a pattern came meanwhile", async () => {
    const path = "D:/Office/Recordings";
    serveInvented();
    const job = await firstJob();
    let excludes = [path];
    serveInvented({}, (request) =>
      request.path === "/jobs"
        ? Response.json([{ ...job, excludes }])
        : answers(() => list(path))(request),
    );
    await show(<LargePage id={1} path={null} />);
    excludes = [path, "Rec*"];
    await press(text("large.take_in.named", { name: "Recordings" }));
    expect(sent.at(-1)?.body).toMatchObject({ excludes: ["Rec*"] });
    expect(shown()).not.toContain(text("large.taken_in", { name: "Recordings" }));
    expect(document.querySelector(".large-folder [role=status]")?.textContent).toBe(
      text("large.pattern"),
    );
  });

  it("show a job of one file, and what a newest backup from before has", async () => {
    await withJob(
      { paths: ["D:/new"] },
      answers((path) => (path === null ? list("D:/old") : problem(404, "not_found"))),
    );
    await show(<LargePage id={1} path={null} />);
    expect(rows()[0]?.textContent).toContain("old");
    expect(rows()[0]?.textContent).toContain(text("large.out"));
    expect(rows()[0]?.querySelector("button")).toBeNull();
  });

  it.each([
    [null, "/jobs/1"],
    ["D:/Office/gone", "/jobs/1/large"],
  ])("explain that there is nothing at %s, with a way on", async (path, to) => {
    await withJob(
      {},
      answers(() => problem(404, "not_found")),
    );
    await show(<LargePage id={1} path={path} />);
    expect(document.querySelector(".large-nothing p")?.textContent).toBe(text("large.gone"));
    expect(document.querySelector(".large-nothing a")?.getAttribute("href")).toBe(to);
  });

  const busy = () =>
    Response.json({ code: "busy" }, { status: 503, headers: { "retry-after": "2" } });

  /** `show` waits a moment, which no real clock brings to an end here. */
  const showSlowly = async () => {
    const showing = show(<LargePage id={1} path={null} />);
    await vi.advanceTimersByTimeAsync(10);
    await showing;
  };

  it("wait by themselves while the server adds up", async () => {
    let asked = 0;
    await withJob(
      {},
      answers(() => ((asked += 1) < 3 ? busy() : list("D:/Office/a"))),
    );
    vi.useFakeTimers();
    await showSlowly();
    await act(() => vi.advanceTimersByTimeAsync(1_900));
    expect(asked).toBe(1);
    expect(document.querySelector(".browse [role=status]")?.textContent).toBe(
      text("large.counting"),
    );
    await act(() => vi.advanceTimersByTimeAsync(2_200));
    expect(asked).toBe(3);
    expect(rows()).toHaveLength(1);
    expect(shown()).not.toContain(text("large.counting"));
  });

  it("give up after some minutes, and stop when nobody looks any more", async () => {
    let asked = 0;
    await withJob(
      {},
      answers(() => ((asked += 1), busy())),
    );
    vi.useFakeTimers();
    await showSlowly();
    await act(() => vi.advanceTimersByTimeAsync(4 * 60_000));
    expect(document.querySelector(".error")).toBeNull();
    await act(() => vi.advanceTimersByTimeAsync(2 * 60_000));
    expect(document.querySelector(".error")?.textContent).toBe(text("error.busy"));
    clear();
    const before = asked;
    await withJob(
      {},
      answers(() => ((asked += 1), busy())),
    );
    await showSlowly();
    await act(() => vi.advanceTimersByTimeAsync(10));
    clear();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(asked).toBe(before + 1);
  });

  it("are left out from now on, and taken in again", async () => {
    serveInvented();
    await show(<LargePage id={1} path={null} />);
    const name = rows()[0]?.querySelector("a")?.textContent ?? "";
    await press(text("large.leave_out.named", { name }));
    const saved = () => sent.filter(({ method }) => method === "PUT").at(-1)?.body;
    expect(saved()).toMatchObject({ excludes: having(`D:/Office/${name}`) });
    expect(shown()).toContain(text("large.left_out", { name }));
    expect(rows()[0]?.textContent).toContain(text("large.out"));
    await press(text("large.take_in.named", { name }));
    expect(saved()).toMatchObject({ excludes: lacking(`D:/Office/${name}`) });
    expect(shown()).toContain(text("large.taken_in", { name }));
  });

  it("change nothing else that somebody changed meanwhile", async () => {
    serveInvented();
    await show(<LargePage id={1} path={null} />);
    const name = rows()[0]?.querySelector("a")?.textContent ?? "";
    const job = await firstJob();
    await fetch("/api/v1/jobs/1", {
      method: "PUT",
      body: JSON.stringify({ ...job, name: "Renamed" }),
    });
    await press(text("large.leave_out.named", { name }));
    expect(sent.at(-1)?.body).toMatchObject({ name: "Renamed" });
  });

  it("offer nothing for a name no pattern fits, and say why", async () => {
    serveInvented({}, ({ path }) =>
      path.startsWith("/jobs/1/large")
        ? Response.json({
            snapshot_id: 1,
            items: [{ path: "D:/Office/a*b", is_folder: true, bytes: 5, files: 1 }],
            total_bytes: 5,
          })
        : undefined,
    );
    await show(<LargePage id={1} path={null} />);
    expect(rows()[0]?.querySelector("button")).toBeNull();
    expect(rows()[0]?.textContent).toContain(text("large.sign"));
  });

  it("wait for the first backup", async () => {
    serveInvented({}, ({ path }) =>
      path.startsWith("/jobs/1/large") ? problem(409, "no_backup") : undefined,
    );
    await show(<LargePage id={1} path={null} />);
    expect(document.querySelector(".large-nothing p")?.textContent).toBe(text("large.no_backup"));
    expect(document.querySelector(".large-nothing a")?.getAttribute("href")).toBe("/jobs/1");
    expect(document.querySelector(".error")).toBeNull();
  });
});

describe("backing up when a drive is connected", () => {
  const label = (drive: string) => text("connect.label", { drive });

  it("is offered for the drive with the folders, with a rest in between", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} paths={["E:"]} />);
    await settle();
    await tick(label("Travel disk (E:\\)"));
    const hours = document.querySelector<HTMLInputElement>(".on-connect input[type=number]");
    if (!hours) throw new Error("no hours");
    expect(hours.value).toBe("12");
    type(hours, "0");
    expect(shown()).toContain(text("connect.missing"));
    expect(buttons(text("job.create"))[0]?.disabled).toBe(true);
    type(hours, "24");
    await press(text("job.create"));
    expect(sent.at(-1)?.body).toMatchObject({
      on_connect: { volume: "7a1b-22d4", every_hours: 24 },
    });
  });

  it("says so when the program on the computer is too old for it", async () => {
    serveInvented({}, ({ path }) =>
      path === "/devices/1/jobs" ? problem(409, "unsupported") : undefined,
    );
    await show(<NewJob deviceId={1} paths={["E:"]} />);
    await settle();
    await tick(label("Travel disk (E:\\)"));
    await press(text("job.create"));
    expect(document.querySelector("form [role=alert] .error")?.textContent).toBe(
      text("limits.unsupported"),
    );
  });

  it("is not offered where it cannot work", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} />);
    await settle();
    expect(document.querySelector(".on-connect")).toBeNull();
  });

  it("offers neither folders nor drives where the program is too old for them", async () => {
    serveInvented({}, ({ path }) =>
      path === "/devices" ? Response.json([{ ...DEVICE, online: true }]) : undefined,
    );
    await show(<NewJob deviceId={1} paths={["E:"]} />);
    await settle();
    expect(sent.some(({ path }) => path.endsWith("/suggestions"))).toBe(false);
    expect(document.querySelector(".suggested, .on-connect")).toBeNull();
    expect(shown()).not.toContain(text("suggest.looking"));
    clear();
    await connected(["E:"], "7a1b-22d4", { ...DEVICE, online: true });
    await show(<EditJob id={1} />);
    await settle();
    expect(box(label(text("connect.drive"))).checked).toBe(true);
  });

  const connected = async (paths: string[], volume: string, device?: object) => {
    serveInvented();
    const job = await firstJob();
    const own = { ...job, paths, schedules: [], on_connect: { volume, every_hours: 6 } };
    serveInvented({}, ({ path }) => {
      if (path === "/devices" && device) return Response.json([device]);
      return path === "/jobs" ? Response.json([own]) : undefined;
    });
  };

  it("says so when the folders lie elsewhere, and stays when the drive is away", async () => {
    await connected(["D:/Office"], "7a1b-22d4");
    await show(<EditJob id={1} />);
    await settle();
    expect(shown()).toContain(text("connect.apart"));
    clear();
    await connected(["F:/Notes"], "gone");
    await show(<EditJob id={1} />);
    await settle();
    expect(box(label(text("connect.drive"))).checked).toBe(true);
    expect(shown()).not.toContain(text("connect.apart"));
  });

  it("is told on the page of the job, also without a schedule", async () => {
    await connected(["E:"], "7a1b-22d4");
    await show(<JobPage id={1} />);
    expect(shown()).toContain(text("connect.text", { hours: 6 }));
    expect(shown()).not.toContain(text("schedule.none"));
  });
});

describe("pausing a job", () => {
  const saved = () => sent.filter(({ method }) => method === "PUT").at(-1)?.body;

  it("takes one click on its page, and one to go on", async () => {
    serveInvented();
    await show(<JobPage id={1} />);
    await press(text("job.pause"));
    expect(saved()).toMatchObject({ enabled: false, name: "Documents" });
    expect(document.querySelector(".pausing [role=status]")?.textContent).toBe(
      text("job.paused.text"),
    );
    await press(text("job.resume"));
    expect(saved()).toMatchObject({ enabled: true });
    expect(document.querySelector(".pausing [role=status]")?.textContent).toBe("");
  });

  it("shows beside the job, and stays when the job is changed", async () => {
    serveInvented();
    await fetch("/api/v1/jobs/1", {
      method: "PUT",
      body: JSON.stringify({ ...(await firstJob()), enabled: false }),
    });
    await show(<DevicePage id={1} />);
    expect(document.querySelector(".job-last")?.textContent).toContain(text("job.paused"));
    clear();
    await show(<EditJob id={1} />);
    await settle();
    expect(shown()).toContain(text("job.paused.text"));
    await press(text("save"));
    expect(saved()).toMatchObject({ enabled: false });
  });

  const elsewhere = async (change: object) => {
    const job = { ...(await firstJob()), ...change };
    await fetch("/api/v1/jobs/1", { method: "PUT", body: JSON.stringify(job) });
  };

  it("takes the job as it is by now", async () => {
    serveInvented();
    await show(<JobPage id={1} />);
    await elsewhere({ name: "Renamed", excludes: ["*.iso"] });
    await press(text("job.pause"));
    expect(saved()).toMatchObject({ enabled: false, name: "Renamed", excludes: ["*.iso"] });
  });

  it.each([true, false])("is not undone by saving a form from before, on: %s", async (enabled) => {
    serveInvented();
    await elsewhere({ enabled: !enabled });
    await show(<EditJob id={1} />);
    await settle();
    await elsewhere({ enabled });
    await press(text("save"));
    expect(saved()).toMatchObject({ enabled });
  });

  it("sends nothing for a job that a move holds by now", async () => {
    const now: { held?: string } = {};
    serveInvented();
    const job = await firstJob();
    serveInvented({}, ({ path }) =>
      path === "/jobs"
        ? Response.json([{ ...job, enabled: now.held === undefined, ...now }])
        : undefined,
    );
    await show(<JobPage id={1} />);
    now.held = "restoring";
    await press(text("job.pause"));
    expect(sent).toHaveLength(0);
    expect(shown()).toContain(text("held.restoring"));
  });

  it.each(["restoring", "restore_failed"])("is not what a move does: %s", async (held) => {
    expect(isPaused({ enabled: false, held: "restoring" })).toBe(false);
    await withJob({ enabled: false, held });
    await show(<JobPage id={1} />);
    expect(document.querySelector(".pausing")).toBeNull();
    expect(shown()).not.toContain(text("job.paused.text"));
    clear();
    await show(<DevicePage id={1} />);
    expect(document.querySelector(".job-name")).not.toBeNull();
    expect(document.querySelector(".job")?.textContent).not.toContain(text("job.paused"));
    clear();
    await show(<EditJob id={1} />);
    await settle();
    expect(shown()).not.toContain(text("job.paused.text"));
    expect(shown().includes(text("job.turns_on"))).toBe(held === "restoring");
  });

  it("is not there for a job that only starts by hand", async () => {
    serveInvented();
    const job = { ...(await firstJob()), schedules: [] };
    serveInvented({}, ({ path }) => (path === "/jobs" ? Response.json([job]) : undefined));
    await show(<JobPage id={1} />);
    expect(buttons(text("job.pause"))).toHaveLength(0);
  });
});

describe("the guide to scripts", () => {
  it("writes the command for each system", () => {
    expect(templateCommand("windows", "D:\\Hangar\\data\\hooks", "sqlite")).toBe(
      "& 'D:\\Hangar\\service\\hangar-backup-agent.exe' hook-template sqlite",
    );
    expect(templateCommand("windows", "elsewhere", "docker")).toBe(
      "& 'C:\\Program Files\\Hangar Backup\\service\\hangar-backup-agent.exe' hook-template docker",
    );
    expect(templateCommand("linux", "/x", "postgresql")).toBe(
      "sudo /usr/local/bin/hangar-backup-agent hook-template postgresql",
    );
    expect(templateCommand("macos", "/x", "mariadb")).toContain("'/Library/Application Support/");
  });

  it("says for each kind what the script needs and where that belongs", async () => {
    serveInvented();
    await show(<EditJob id={1} />);
    const step = () => document.querySelectorAll(".hook-guide ol > li")[1]?.textContent;
    expect(step()).toContain("systemprofile\\AppData\\Roaming\\postgresql\\pgpass.conf");
    await tick("MariaDB / MySQL");
    expect(step()).toBe(text("hooks.guide.fill.mariadb"));
    await tick("SQLite");
    expect(step()).toContain(text("hooks.guide.fill.sqlite"));
    expect(step()).toContain("sqlite3.exe");
    await tick("Docker");
    expect(step()).toBe(text("hooks.guide.fill.docker"));
    expect(shown()).toContain(text("hooks.guide.containers"));
  });

  it("adds the folder of the export to the job", async () => {
    serveInvented();
    await show(<EditJob id={1} />);
    await press(text("hooks.guide.add"));
    const place = "C:/Program Files/Hangar Backup/data/export/postgresql";
    expect(document.querySelector(".paths")?.textContent).toContain(place.replaceAll("/", "\\"));
    expect(document.activeElement?.textContent).toBe(text("hooks.guide.added"));
    await press(text("save"));
    expect(sent.at(-1)?.body).toMatchObject({ paths: ["D:/Office", place] });
  });

  it("shows the new script by itself", async () => {
    const names = ["old.ps1"];
    serveInvented({}, ({ path }) =>
      path.endsWith("/hooks") ? Response.json({ names, folder: "C:\\x" }) : undefined,
    );
    await show(<EditJob id={1} />);
    const guide = document.querySelector<HTMLDetailsElement>(".hook-guide");
    if (!guide) throw new Error("no guide");
    vi.useFakeTimers();
    act(() => {
      guide.open = true;
      guide.dispatchEvent(new Event("toggle"));
    });
    await act(() => vi.advanceTimersByTimeAsync(10));
    expect(guide.textContent).toContain(text("hooks.guide.waiting"));
    names.push("postgresql-before.ps1");
    await act(() => vi.advanceTimersByTimeAsync(6_000));
    expect(guide.textContent).toContain(
      text("hooks.guide.new", { names: "postgresql-before.ps1" }),
    );
    const offered = [...document.querySelectorAll(".hooks select")][0]?.textContent;
    expect(offered).toContain("postgresql-before.ps1");
  });
});
