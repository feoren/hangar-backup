// Deleting and keeping backups, alarms, versions, limits, scripts and what the settings watch over,
// against the invented server, which holds to the wire types.

import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { fetchRuns, MAX_DELETIONS } from "./api";
import { DevicePage, DeviceSettingsPage } from "./DevicePage";
import { EditJob } from "./JobForm";
import { Overview, REFRESH_MS } from "./Overview";
import { History, JobPage, RunPage } from "./Runs";
import { Settings } from "./Settings";
import { SnapshotPage } from "./SnapshotPage";
import { StatisticsPage } from "./StatisticsPage";
import { VersionsPage } from "./VersionsPage";
import { clear, click, problem, sent, serveInvented, settle, show, shown, type } from "./testing";
import { text } from "./text";
import { SECRET_KEPT } from "./watch";

const DAY = 86_400;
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
  localStorage.clear();
});
afterEach(clear);

const boxes = () => [...document.querySelectorAll<HTMLInputElement>(".row .pick input")];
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
/** The button of the open dialog, as the page behind it may have one of the same name. */
const answer = (label: string) =>
  press([...dialog().querySelectorAll("button")].find((button) => button.textContent === label));
function field(label: string, within: ParentNode = document): HTMLInputElement {
  const found = [...within.querySelectorAll("label")].find((one) => one.textContent === label);
  const input = found && (found.querySelector("input") ?? document.getElementById(found.htmlFor));
  if (!(input instanceof HTMLInputElement)) throw new Error(`no field ${label}`);
  return input;
}

/** As many runs of one job as asked for, newest first. */
const runs = (kinds: string[], details: object = {}) =>
  kinds.map((kind, index) => ({
    id: 100 - index,
    job_id: 3,
    job_name: "Documents",
    device_id: 1,
    device_name: "Laptop",
    trigger: "schedule",
    kind,
    state: "succeeded",
    started_at: Math.floor(Date.now() / 1000) - index * DAY - 3600,
    finished_at: Math.floor(Date.now() / 1000) - index * DAY - 3000,
    stats: {
      files: 2,
      folders: 1,
      bytes: 2000,
      files_read: 2,
      bytes_read: 2000,
      bytes_uploaded: 900,
      files_skipped: 0,
    },
    current_path: null,
    message: null,
    restorable: true,
    ...details,
  }));
const serveRuns = (
  list: object[],
  other: Parameters<typeof serveInvented>[1] = () => undefined,
) => {
  serveInvented({}, (request) =>
    request.path.startsWith("/runs?") ? Response.json(list) : other(request),
  );
};

it("shows every page from what the server answers", async () => {
  serveInvented({ alarms: true });
  const pages = [
    <Overview key="overview" />,
    <History key="history" />,
    <StatisticsPage key="statistics" />,
    <Settings key="told" {...SESSION} tab="told" />,
    <Settings key="safe" {...SESSION} tab="safe" />,
    <Settings key="people" {...SESSION} tab="people" />,
    <Settings key="access" {...SESSION} tab="access" />,
    <DevicePage key="device" id={1} />,
  ];
  for (const page of pages) {
    await show(page);
    expect(document.querySelector("h1")).not.toBeNull();
    expect(document.querySelector(".error")).toBeNull();
    clear();
  }
});

it("deletes chosen backups from the history and says how many went", async () => {
  serveInvented();
  await show(<History />);
  const before = document.querySelectorAll(".row .row-pick input").length;
  await press(boxes()[0]);
  await press(boxes()[1]);
  expect(document.querySelector(".chosen-bar")?.textContent).toContain("2");
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  expect(dialog().textContent).toContain(text("delete.several", { count: 2 }));
  expect(dialog().textContent).toContain(text("delete.lost"));
  expect(sent).toEqual([]);
  await answer(text("delete.submit"));
  expect(sent.map(({ method, path }) => `${method} ${path}`)).toEqual(["POST /snapshots/delete"]);
  expect(sent[0]?.header).toBe("1");
  expect(document.querySelector("dialog")).toBeNull();
  expect(document.querySelector(".list-news")?.textContent).toBe(
    text("delete.done", { count: "2" }),
  );
  expect(document.querySelector(".chosen-bar")).toBeNull();
  expect(document.querySelectorAll(".row .row-pick input").length).toBe(before - 2);
});

it("warns before the last backup of a job goes, and before its last full one", async () => {
  serveRuns(runs(["incremental", "full"]));
  await show(<History />);
  await press(boxes()[1]);
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  expect(dialog().textContent).toContain(text("delete.last_full", { job: "Documents" }));
  await answer(text("cancel"));
  await press(boxes()[0]);
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  expect(dialog().textContent).toContain(text("delete.last", { job: "Documents" }));
  await answer(text("cancel"));
  // An incremental one leaves the full one behind.
  await press(boxes()[1]);
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  expect(dialog().querySelector(".notice")).toBeNull();
});

it("deletes nothing while it cannot tell what is left, and lets look again", async () => {
  let broken = false;
  const list = runs(["incremental", "full"]);
  serveInvented({}, ({ path }) => {
    if (!path.startsWith("/runs?")) return undefined;
    return broken && path.includes("job_id=") ? problem(500, "other") : Response.json(list);
  });
  await show(<History />);
  await press(boxes()[1]);
  broken = true;
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  const remove = () => dialog().querySelector<HTMLButtonElement>(".danger");
  expect(remove()?.disabled).toBe(true);
  expect(dialog().querySelector("[role=alert]")?.textContent).toContain(text("delete.unknown"));
  broken = false;
  await answer(text("retry"));
  expect(dialog().textContent).not.toContain(text("delete.unknown"));
  expect(dialog().textContent).toContain(text("delete.last_full", { job: "Documents" }));
  expect(remove()?.disabled).toBe(false);
});

it("says how many are left when deleting many stops halfway, and goes on from there", async () => {
  let list = runs(Array.from({ length: MAX_DELETIONS + 2 }, () => "full")).map((run) => ({
    ...run,
    id: run.id + MAX_DELETIONS,
  }));
  let calls = 0;
  serveInvented({}, ({ path, body }) => {
    if (path.startsWith("/runs?")) return Response.json(list);
    if (path !== "/snapshots/delete") return undefined;
    calls += 1;
    if (calls === 2) return problem(500, "other");
    const asked = body !== null && typeof body === "object" && "ids" in body ? body.ids : [];
    const ids = Array.isArray(asked) ? asked.map(Number) : [];
    list = list.filter(({ id }) => !ids.includes(id));
    return Response.json({ deleted: ids, refused: [] });
  });
  await show(<History />);
  // All of them means all that are shown: nobody deletes what they have not seen.
  await click(text("more"));
  await press(boxes()[0]);
  await click(text("browse.all"));
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  await answer(text("delete.submit"));
  const told = dialog().querySelector("[role=alert]")?.textContent;
  expect(told).toContain(text("error.other"));
  expect(told).toContain(text("delete.done", { count: "1,000" }));
  expect(told).toContain(text("delete.rest", { count: "2" }));
  expect(boxes().length).toBe(2);
  await answer(text("delete.submit"));
  expect(sent.length).toBe(3);
  expect(list).toEqual([]);
  expect(document.querySelector("dialog")).toBeNull();
}, 60_000);

it("shows the last few backups of a job first, and goes on where the new lines start", async () => {
  const list = runs(Array.from({ length: 15 }, () => "full"));
  serveInvented({}, ({ path }) => (path.startsWith("/runs?") ? Response.json(list) : undefined));
  await show(<JobPage id={1} />);
  const rows = () => document.querySelectorAll(".by-moment .row");
  expect(rows().length).toBe(10);
  await click(text("more"));
  expect(rows().length).toBe(15);
  expect(rows()[10]?.contains(document.activeElement)).toBe(true);
});

it("keeps what was chosen on the screen when a backup is added", async () => {
  const all = runs(Array.from({ length: 12 }, () => "full"));
  let list = all.slice(1);
  serveInvented({}, ({ path }) => {
    return path.startsWith("/runs?") ? Response.json(list) : undefined;
  });
  const look = vi.spyOn(globalThis, "setTimeout");
  await show(<JobPage id={1} />);
  expect(boxes().length).toBe(11);
  await press(boxes()[10]);
  list = all;
  // The page looks again.
  act(() => {
    for (const [again, wait] of look.mock.calls) if (wait === REFRESH_MS) again();
  });
  look.mockRestore();
  await settle();
  expect(boxes().length).toBe(12);
  expect(boxes()[11]?.checked).toBe(true);
});

it("sets the focus on what was deleted instead of losing it", async () => {
  serveInvented();
  await show(<History />);
  await press(boxes()[0]);
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  await answer(text("delete.submit"));
  const told = () => document.activeElement?.textContent;
  expect(told()).toBe(text("delete.done", { count: "1" }));
  act(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  });
  await click(text("backup.remove"));
  await answer(text("delete.submit"));
  expect(told()).toBe(text("delete.done", { count: "1" }));
  const link = document.querySelector('.row a[href^="/backups/"]')?.getAttribute("href");
  clear();
  await show(<RunPage id={Number(link?.split("/").at(-1))} />);
  await click(text("backup.remove"));
  await answer(text("delete.submit"));
  expect(told()).toBe(text("delete.done", { count: "1" }));
});

it("offers no kept backup for deletion and says why the server refused one", async () => {
  const [first, second, third] = runs(["full", "full", "full"]);
  serveRuns([{ ...first, kept: "Before the move" }, { ...second }, { ...third }], ({ path }) =>
    path === "/snapshots/delete"
      ? Response.json({ deleted: [98], refused: [{ id: 99, reason: "restoring" }] })
      : undefined,
  );
  await show(<History />);
  expect(boxes().map((box) => box.disabled)).toEqual([true, false, false]);
  expect(shown()).toContain("Before the move");
  await press(boxes()[1]);
  await press(boxes()[2]);
  await press(document.querySelector<HTMLElement>(".chosen-bar .danger"));
  await answer(text("delete.submit"));
  expect(dialog().textContent).toContain(text("delete.refused", { count: "1" }));
  expect(dialog().textContent).toContain(text("delete.done", { count: "1" }));
  expect(dialog().textContent).toContain(text("delete.why.restoring"));
});

it("keeps a backup under a name and lets it go again", async () => {
  serveInvented();
  await show(<JobPage id={2} />);
  expect(document.querySelector(".kept")).toBeNull();
  await click(text("keep.start"));
  type(field(text("name"), dialog()), "  Before the move ");
  await answer(text("keep.submit"));
  expect(sent.at(-1)).toMatchObject({
    method: "PUT",
    body: { label: "Before the move" },
  });
  expect(sent.at(-1)?.path).toMatch(/^\/snapshots\/\d+\/keep$/);
  expect(document.querySelector(".kept")?.textContent).toContain("Before the move");
  await click(text("keep.end"));
  await answer(text("keep.end"));
  expect(sent.at(-1)).toMatchObject({ method: "DELETE", path: sent.at(-2)?.path });
  expect(document.querySelector(".kept")).toBeNull();
});

it("lists the backups of one job in one card, with the day in each line", async () => {
  serveInvented();
  await show(<JobPage id={1} />);
  expect(document.querySelectorAll(".day").length).toBe(0);
  expect(document.querySelectorAll(".by-moment").length).toBe(1);
  expect(boxes().length).toBeGreaterThan(2);
});

it("leads from an alarm to the earlier backup and lets it be settled", async () => {
  serveInvented({ alarms: true });
  await show(<Overview />);
  const alarm = document.querySelector(".alarm");
  expect(alarm?.textContent).toContain(text("alarm.title"));
  expect(alarm?.querySelector('a[href^="/backups/"]')?.textContent).toBe(text("alarm.before"));
  await click(text("alarm.dismiss"));
  expect(sent.at(-1)?.path).toMatch(/^\/alarms\/\d+\/dismiss$/);
  expect(document.querySelector(".alarm")).toBeNull();
});

it("shows the earlier versions of a file, each to download and to get back", async () => {
  serveInvented();
  await show(<VersionsPage id={1} path="D:/Office/Budget 2027.xlsx" />);
  const lines = document.querySelectorAll(".versions .row");
  expect(lines.length).toBeGreaterThan(1);
  const file = lines[0]?.querySelector<HTMLAnchorElement>("a[download]");
  expect(file?.getAttribute("href")).toMatch(/^\/api\/v1\/snapshots\/\d+\/file\?path=/);
  await click(text("restore"));
  expect(dialog()).toBeTruthy();
});

it("leads from an opened backup to the versions of a file", async () => {
  serveInvented();
  await show(<JobPage id={1} />);
  const opened = document.querySelector('a[href^="/backups/"]')?.getAttribute("href");
  clear();
  await show(<SnapshotPage id={Number(opened?.split("/").at(-1))} path="D:/Office" />);
  expect(document.querySelector('a[href*="/versions?path="]')).not.toBeNull();
});

it("limits a computer that can be limited, and offers it to no other", async () => {
  serveInvented();
  await show(<DeviceSettingsPage id={1} />);
  await press(field(text("limits.battery")));
  await press(field(text("limits.speed")));
  type(field(text("limits.speed.unit")), "20");
  const form = document.querySelector<HTMLFormElement>("section[aria-labelledby=limits] form");
  act(() => form?.requestSubmit());
  await settle();
  expect(sent.at(-1)).toMatchObject({ method: "PUT", path: "/devices/1/limits" });
  expect(sent.at(-1)?.body).toMatchObject({
    wait_on_battery: true,
    upload_kib_per_second: 2441,
  });
});

it("sends the limits that were set and nothing for a computer that has none", async () => {
  serveInvented({}, ({ path }) =>
    path === "/devices"
      ? Response.json([
          {
            id: 1,
            name: "Laptop",
            platform: "windows",
            os_version: null,
            agent_version: "0.1.0",
            enrolled_at: 1,
            last_seen_at: 1,
            online: true,
          },
        ])
      : undefined,
  );
  await show(<DeviceSettingsPage id={1} />);
  expect(document.querySelector("section[aria-labelledby=limits] form")).toBeNull();
});

it("chooses scripts of the computer for a job", async () => {
  serveInvented();
  await show(<EditJob id={1} />);
  const choice = [...document.querySelectorAll<HTMLSelectElement>(".hooks select")][0];
  expect(choice).toBeDefined();
  act(() => {
    if (!choice) return;
    choice.value = "mail-stop.ps1";
    choice.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await press(
    [...document.querySelectorAll("button")].find((one) => one.textContent === text("save")),
  );
  const saved = sent.find(({ method }) => method === "PUT");
  expect(saved?.body).toMatchObject({ hooks: { before: "mail-stop.ps1", after: null } });
});

const card = (id: string) => {
  const found = document.querySelector(`section[aria-labelledby=${id}]`);
  if (!found) throw new Error(`no card ${id}`);
  return found;
};
const buttonIn = (id: string, label: string) =>
  [...card(id).querySelectorAll("button")].find((button) => button.textContent === label);

const NO_NOTICES = { channels: [], events: ["backup_failed"], overdue_days: 3, language: "en" };
const NTFY = { type: "ntfy", url: "https://ntfy.sh", topic: "backup-invented", token: null };

/** In the question that lies above the dialog of the settings. */
const showPassword = async () => {
  const question = [...document.querySelectorAll("dialog")].at(-1);
  if (question?.querySelector("h2")?.textContent !== text("identify")) throw new Error("not asked");
  type(field(text("password.label"), question), "invented password");
  const buttons = [...question.querySelectorAll("button")];
  await press(buttons.find((one) => one.textContent === text("factor.confirm")));
};

/** Two recipients; what is saved stays saved, and `broken` tells how a change is refused. */
const serveNotices = (
  broken: () => Response | undefined = () => undefined,
  channels: object[] = [NTFY, { ...NTFY, topic: "second" }],
) => {
  let stored: unknown = { ...NO_NOTICES, channels };
  serveInvented({}, ({ path, method, body }) => {
    if (path !== "/notices") return undefined;
    if (method === "GET") return Response.json(stored);
    const refused = broken();
    if (!refused) stored = body;
    return refused ?? new Response(null, { status: 204 });
  });
};

it("saves a new recipient at once, tries it and keeps its password", async () => {
  serveInvented();
  const body = JSON.stringify({ ...NO_NOTICES, password: "invented password" });
  await fetch("/api/v1/notices", { method: "PUT", body });
  sent.length = 0;
  await show(<Settings {...SESSION} tab="told" />);
  await click(text("notices.add"));
  type(field(text("notices.mail.to"), dialog()), "alex@example.org, sam@example.org");
  type(field(text("notices.mail.from"), dialog()), "backup@example.org");
  type(field(text("notices.mail.host"), dialog()), "mail.example.org");
  type(field(text("notices.mail.user"), dialog()), "backup");
  type(field(text("password.label"), dialog()), "invented");
  await answer(text("save"));
  const channel = { type: "mail", to: ["alex@example.org", "sam@example.org"] };
  expect(sent.length).toBe(1);
  expect(sent[0]).toMatchObject({ method: "PUT", path: "/notices" });
  // The server talks to nobody new before the password is shown.
  await showPassword();
  expect(sent[0]?.body).toMatchObject({ channels: [{ ...channel, password: "invented" }] });
  expect(document.querySelector("dialog")).toBeNull();
  expect(card("notices").textContent).toContain(text("saved"));
  // Opened again: the server shows no password any more and keeps the one it has.
  await click(text("edit"));
  await answer(text("save"));
  expect(sent.at(-1)?.body).toMatchObject({ channels: [{ ...channel, password: SECRET_KEPT }] });
  await click(text("notices.test"));
  expect(sent.at(-1)).toMatchObject({ method: "POST", path: "/notices/test" });
  expect(shown()).toContain(text("notices.arrived"));
});

it("keeps the dialog of a recipient open when it could not be saved", async () => {
  serveNotices(() => problem(500, "other"));
  await show(<Settings {...SESSION} tab="told" />);
  await press(buttonIn("notices", text("edit")));
  type(field(text("notices.ntfy.topic"), dialog()), "changed");
  await answer(text("save"));
  expect(dialog().querySelector("[role=alert]")?.textContent).toBe(text("error.other"));
  expect(field(text("notices.ntfy.topic"), dialog()).value).toBe("changed");
  await answer(text("cancel"));
  expect(card("notices").querySelector(".channels")?.textContent).toContain("backup-invented");
});

it("removes a recipient at once, after a question", async () => {
  serveNotices();
  await show(<Settings {...SESSION} tab="told" />);
  const rows = () => card("notices").querySelectorAll(".channels li").length;
  await press(card("notices").querySelector<HTMLElement>(".channels .plain"));
  expect(sent).toEqual([]);
  await answer(text("remove"));
  expect(sent.map(({ method }) => method)).toEqual(["PUT"]);
  expect(sent[0]?.body).toMatchObject({ channels: [{ topic: "second" }] });
  expect(rows()).toBe(1);
  expect(document.activeElement?.textContent).toBe(text("saved"));
});

it("tells in the dialog that the last recipient stays, and removes it on the next try", async () => {
  let broken = true;
  serveNotices(() => (broken ? problem(500, "other") : undefined), [NTFY]);
  await show(<Settings {...SESSION} tab="told" />);
  await press(card("notices").querySelector<HTMLElement>(".channels .plain"));
  await answer(text("remove"));
  expect(dialog().querySelector("[role=alert]")?.textContent).toBe(text("error.other"));
  expect(dialog().textContent).toContain("backup-invented");
  broken = false;
  await answer(text("remove"));
  expect(sent.at(-1)?.body).toMatchObject({ channels: [] });
  expect(document.querySelector("dialog")).toBeNull();
  expect(card("notices").querySelector(".channels")).toBeNull();
});

it("names the same recipient until the server has answered", async () => {
  serveNotices();
  const usual = fetch;
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  vi.stubGlobal("fetch", async (address: string, init?: RequestInit) => {
    if (init?.method === "PUT") await held;
    return usual(address, init);
  });
  await show(<Settings {...SESSION} tab="told" />);
  await press(card("notices").querySelector<HTMLElement>(".channels .plain"));
  await answer(text("remove"));
  expect(dialog().textContent).toContain("backup-invented");
  expect(dialog().textContent).not.toContain("second");
  release();
  await settle();
  expect(document.querySelector("dialog")).toBeNull();
  expect(sent.at(-1)?.body).toMatchObject({ channels: [{ topic: "second" }] });
});

it("removes the chosen recipient also when the list changed in between", async () => {
  let channels: object[] = [NTFY, { ...NTFY, topic: "second" }];
  let broken = true;
  serveInvented({}, ({ path, method }) => {
    if (path !== "/notices") return undefined;
    if (method === "GET") return Response.json({ ...NO_NOTICES, channels });
    if (!broken) return new Response(null, { status: 204 });
    // Somebody else adds one before it, and this change is refused.
    channels = [{ ...NTFY, topic: "added elsewhere" }, ...channels];
    return problem(500, "other");
  });
  await show(<Settings {...SESSION} tab="told" />);
  await press(card("notices").querySelector<HTMLElement>(".channels .plain"));
  await answer(text("remove"));
  broken = false;
  await answer(text("remove"));
  expect(sent.at(-1)?.body).toMatchObject({
    channels: [{ topic: "added elsewhere" }, { topic: "second" }],
  });
});

it("saves every tick at once and takes back the one that was refused", async () => {
  let broken = false;
  serveNotices(() => (broken ? problem(500, "other") : undefined));
  await show(<Settings {...SESSION} tab="told" />);
  const box = () => field(text("notices.event.disk_low"), card("notices"));
  await press(box());
  expect(sent.at(-1)?.body).toMatchObject({ events: ["backup_failed", "disk_low"] });
  expect(card("notices").textContent).toContain(text("saved"));
  expect(buttonIn("notices", text("save"))).toBeUndefined();
  broken = true;
  await press(box());
  expect(box().checked).toBe(true);
  expect(card("notices").textContent).toContain(text("error.other"));
  expect(card("notices").textContent).not.toContain(text("saved"));
});

it("loses no tick that follows before the first one is saved", async () => {
  serveNotices();
  await show(<Settings {...SESSION} tab="told" />);
  act(() => {
    field(text("notices.event.disk_low"), card("notices")).click();
  });
  act(() => {
    field(text("notices.event.backup_gaps"), card("notices")).click();
  });
  await settle();
  expect(sent.at(-1)?.body).toMatchObject({
    events: ["backup_failed", "backup_gaps", "disk_low"],
  });
});

it("asks for a stored password again when the mail goes to another server", async () => {
  serveInvented({}, ({ path, method }) =>
    path === "/notices" && method === "GET"
      ? Response.json({
          channels: [
            {
              type: "mail",
              host: "mail.example.org",
              port: 465,
              security: "tls",
              user: "backup",
              password: SECRET_KEPT,
              from: "backup@example.org",
              to: ["alex@example.org"],
            },
          ],
          events: ["backup_failed"],
          overdue_days: 3,
          language: "en",
        })
      : undefined,
  );
  await show(<Settings {...SESSION} tab="told" />);
  await click(text("edit"));
  const secret = () => field(text("password.label"), dialog());
  expect(secret().required).toBe(false);
  type(field(text("notices.mail.host"), dialog()), "mail.example.net");
  expect(secret().required).toBe(true);
  type(field(text("notices.mail.host"), dialog()), "mail.example.org");
  expect(secret().required).toBe(false);
});

it("checks the store on request and shows how far it is", async () => {
  serveInvented();
  await show(<Settings {...SESSION} tab="safe" />);
  await click(text("check.start"));
  expect(sent.at(-1)).toMatchObject({ method: "POST", path: "/check/start" });
  expect(document.querySelector("progress")).not.toBeNull();
  expect(shown()).toContain(text("check.running"));
});

it("names what a check found damaged", async () => {
  serveInvented({}, ({ path }) =>
    path === "/check"
      ? Response.json({
          settings: { every_days: 7 },
          running: null,
          last: {
            started_at: 1_700_000_000,
            finished_at: 1_700_000_900,
            checked: 10,
            bytes: 1000,
            damaged: 2,
            repaired: 0,
            snapshots: [],
          },
        })
      : undefined,
  );
  await show(<Settings {...SESSION} tab="safe" />);
  expect(shown()).toContain(text("check.damaged", { count: "2" }));
  expect(shown()).toContain(text("check.damaged.next"));
});

it("switches the second step on, shows the codes once and asks for both to switch it off", async () => {
  serveInvented();
  await show(<Settings {...SESSION} tab="access" />);
  await press(buttonIn("second-factor", text("factor.enable")));
  type(field(text("password.label"), dialog()), "invented password");
  await answer(text("next"));
  expect(dialog().querySelector("svg[role=img]")).not.toBeNull();
  type(field(text("factor.code"), dialog()), "123456");
  await answer(text("factor.confirm"));
  expect(dialog().querySelectorAll(".codes li").length).toBe(10);
  await answer(text("factor.codes.saved"));
  expect(document.querySelector("dialog")).toBeNull();
  expect(card("second-factor").textContent).toContain(text("factor.on"));
  expect(document.querySelectorAll(".codes li").length).toBe(0);
  await press(buttonIn("second-factor", text("switch_off")));
  expect(dialog().querySelectorAll("input").length).toBe(2);
});

it("closes the recovery codes only by saying that they are saved", async () => {
  serveInvented();
  await show(<Settings {...SESSION} tab="access" />);
  await press(buttonIn("second-factor", text("factor.enable")));
  type(field(text("password.label"), dialog()), "invented password");
  await answer(text("next"));
  type(field(text("factor.code"), dialog()), "123456");
  await answer(text("factor.confirm"));
  const codes = dialog();
  const key = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  act(() => {
    codes.dispatchEvent(key);
    codes.dispatchEvent(new Event("cancel", { cancelable: true }));
    // A browser may close it all the same when Esc is pressed again.
    codes.close();
    codes.click();
  });
  await settle();
  expect(key.defaultPrevented).toBe(true);
  expect(dialog().querySelectorAll(".codes li").length).toBe(10);
  expect(document.querySelector("dialog")?.open).toBe(true);
  await answer(text("factor.codes.saved"));
  expect(document.querySelector("dialog")).toBeNull();
});

it("counts only complete backups as successful and names those with gaps", async () => {
  serveInvented({}, ({ path }) =>
    path.startsWith("/statistics?")
      ? Response.json([
          {
            day: Math.floor((Date.now() / 60_000 - new Date().getTimezoneOffset()) / 1440),
            device_id: 1,
            succeeded: 6,
            warnings: 3,
            failed: 1,
            bytes_uploaded: 1000,
          },
        ])
      : undefined,
  );
  await show(<StatisticsPage />);
  const tile = document.querySelector(".tile");
  expect(tile?.querySelector(".figure")?.textContent).toBe("60%");
  expect(tile?.querySelector(".hint")?.textContent).toBe(
    text("stat.success.gaps", { good: "6", all: "10", gaps: "3" }),
  );
});

it("shows a run with the backup it made", async () => {
  serveInvented();
  await show(<History />);
  const link = document.querySelector('a[href^="/runs/"]')?.getAttribute("href");
  clear();
  await show(<RunPage id={Number(link?.split("/").at(-1))} />);
  expect(document.querySelector('a[href^="/backups/"]')).not.toBeNull();
});

it("tells that a page could not be loaded and lets try again", async () => {
  let broken = true;
  serveInvented({}, ({ path }) =>
    broken && path.includes("/versions") ? problem(500, "other") : undefined,
  );
  await show(<VersionsPage id={1} path="D:/Office/Budget 2027.xlsx" />);
  expect(shown()).toContain(text("error.other"));
  broken = false;
  await click(text("retry"));
  expect(document.querySelector(".versions")).not.toBeNull();
});

const COPY = {
  settings: { target: { type: "folder" }, keep_deleted_days: 30 },
  folder_available: true,
  running: null,
  looking: false,
  complete_at: null,
  snapshots: 0,
};

/** The copy as the server tells it, broken until something is sent. */
const brokenCopy = (error: string, target: object) => {
  serveInvented({}, ({ method, path }) =>
    method === "GET" && path === "/copy" && sent.length === 0
      ? Response.json({ ...COPY, settings: { ...COPY.settings, target }, error })
      : undefined,
  );
};
const BUCKET = {
  type: "s3",
  endpoint: "https://s3.example.com",
  region: "eu",
  bucket: "copies",
  prefix: "",
  access_key: "key",
  secret_key: SECRET_KEPT,
};

it("prepares a bucket too, and leaves the start of the copying to the server", async () => {
  brokenCopy("not_prepared", BUCKET);
  await show(<Settings {...SESSION} tab="safe" />);
  expect(shown()).toContain(text("copy2.bucket.not_prepared"));
  await press(buttonIn("copy", text("copy2.prepare")));
  expect(sent.map(({ path }) => path)).toEqual(["/copy/prepare"]);
  expect(shown()).not.toContain(text("copy2.bucket.not_prepared"));
});

it("tells on the overview when stored data is damaged or the copy is broken", async () => {
  const broken = { ...COPY, error: "foreign" };
  const damaged = {
    settings: { every_days: 30 },
    running: null,
    last: {
      started_at: 1,
      finished_at: 2,
      checked: 9,
      bytes: 9,
      repaired: 0,
      damaged: 1,
      snapshots: [],
    },
  };
  serveInvented({}, ({ path }) =>
    path === "/copy"
      ? Response.json(broken)
      : path === "/check"
        ? Response.json(damaged)
        : undefined,
  );
  await show(<Overview />);
  expect(shown()).toContain(text("notices.event.store_damaged"));
  expect(shown()).toContain(text("notices.event.copy_failed"));
  clear();
  serveInvented();
  await show(<Overview />);
  expect(shown()).not.toContain(text("notices.event.store_damaged"));
  expect(shown()).not.toContain(text("notices.event.copy_failed"));
});

/** The last check found these backups damaged. */
const damaged = (...snapshots: number[]) => {
  serveInvented({ damaged: snapshots }, ({ path }) =>
    path === "/check"
      ? Response.json({
          settings: { every_days: 30 },
          running: null,
          last: {
            started_at: 1,
            finished_at: 2,
            checked: 9,
            bytes: 9,
            repaired: 0,
            damaged: 1,
            snapshots,
          },
        })
      : undefined,
  );
};

it("never says that all is well while stored data is damaged", async () => {
  damaged();
  await show(<Overview />);
  const health = document.querySelector(".health");
  expect(health?.getAttribute("data-state")).toBe("look");
  expect(health?.textContent).not.toContain(text("health.good"));
  expect(health?.textContent).toContain(text("check.damaged.next"));
});

it("shows the damage at the backup and at its job, with what to do", async () => {
  serveInvented();
  const runs = await fetchRuns({ job: 1, before: null });
  const newest = runs.ok ? runs.value.find((run) => run.restorable)?.id : undefined;
  if (newest === undefined) throw new Error("no backup");
  damaged(newest);
  await show(<Overview />);
  expect(document.querySelector(".health")?.textContent).toContain(text("health.why.damaged"));
  expect(document.querySelector('.state[data-state="damaged"]')).not.toBeNull();
  for (const page of [
    <JobPage key="job" id={1} />,
    <RunPage key="run" id={newest} />,
    <SnapshotPage key="backup" id={newest} path={null} />,
  ]) {
    clear();
    damaged(newest);
    await show(page);
    expect(document.querySelector(".notice.damaged")?.textContent).toContain(text("damaged.next"));
  }
  clear();
  damaged(newest);
  await show(<History />);
  expect(document.querySelectorAll('.state[data-state="damaged"]')).toHaveLength(1);
});

it.each([
  ["just after the place was chosen", null],
  ["while the round begins", { started_at: 1, checked: 0, total: 0 }],
])("only says that it is looking at a new place %s", async (_, running) => {
  serveInvented({}, ({ path }) =>
    path === "/copy" ? Response.json({ ...COPY, running, looking: true }) : undefined,
  );
  await show(<Settings {...SESSION} tab="safe" />);
  const card = document.querySelector("#copy, [aria-labelledby='copy']")?.closest(".card");
  expect(card?.textContent).toContain(text("copy2.looking"));
  expect(card?.textContent).not.toContain(text("copy2.running"));
  expect(card?.textContent).not.toContain(text("copy2.never"));
  expect(buttonIn("copy", text("copy2.start"))).toBeUndefined();
});

it("asks for the key of a bucket again when it is another bucket", async () => {
  brokenCopy("not_prepared", BUCKET);
  await show(<Settings {...SESSION} tab="safe" />);
  await press(buttonIn("copy", text("edit")));
  const secret = () => field(text("copy2.secret_key"), dialog());
  expect(secret().required).toBe(false);
  type(field(text("copy2.bucket.name"), dialog()), "others");
  expect(secret().required).toBe(true);
});

it("takes over the copy of another server only after asking", async () => {
  brokenCopy("foreign", { type: "folder" });
  await show(<Settings {...SESSION} tab="safe" />);
  await press(buttonIn("copy", text("copy2.take_over")));
  expect(sent).toEqual([]);
  expect(dialog().textContent).toContain(text("copy2.take_over.text"));
  await answer(text("copy2.take_over"));
  expect(sent.map(({ path }) => path)).toEqual(["/copy/prepare"]);
  expect(document.querySelector("dialog")).toBeNull();
});

it("says so when a copy cannot be taken over", async () => {
  brokenCopy("foreign", { type: "folder" });
  const invented = fetch;
  vi.stubGlobal("fetch", (address: string, init?: RequestInit) =>
    address.endsWith("/copy/prepare")
      ? Promise.resolve(problem(409, "foreign"))
      : invented(address, init),
  );
  await show(<Settings {...SESSION} tab="safe" />);
  await press(buttonIn("copy", text("copy2.take_over")));
  await answer(text("copy2.take_over"));
  expect(dialog().textContent).toContain(text("error.foreign"));
});

/** One part of the settings with the second factor already on. */
async function settingsWithFactor(tab: "safe" | "access") {
  serveInvented();
  await show(<Settings {...SESSION} tab="access" />);
  await press(buttonIn("second-factor", text("factor.enable")));
  type(field(text("password.label"), dialog()), "invented password");
  await answer(text("next"));
  type(field(text("factor.code"), dialog()), "123456");
  await answer(text("factor.confirm"));
  await answer(text("factor.codes.saved"));
  clear();
  await show(<Settings {...SESSION} tab={tab} />);
  sent.length = 0;
}

it("asks for the code as well before it shows the recovery key, and keeps the password", async () => {
  await settingsWithFactor("safe");
  await click(text("key.show"));
  type(field(text("password.label")), "invented password");
  await click(text("key.show"));
  expect(field(text("password.label")).value).toBe("invented password");
  expect(shown()).not.toContain(text("error.code_needed"));
  type(field(text("factor.code")), "12");
  await click(text("key.show"));
  expect(shown()).toContain(text("error.code"));
  expect(field(text("password.label")).value).toBe("invented password");
  type(field(text("factor.code")), "123 456");
  await click(text("key.show"));
  expect(sent.at(-1)?.body).toEqual({ password: "invented password", code: "123456" });
  expect(document.querySelector(".key-value")).not.toBeNull();
});

it("asks for the code as well before it changes the password", async () => {
  await settingsWithFactor("access");
  await click(text("password.change"));
  type(field(text("password.old")), "invented password");
  type(field(text("password.new")), "another password");
  type(field(text("password.repeat")), "another password");
  await click(text("password.change"));
  type(field(text("factor.code")), "123456");
  await click(text("password.change"));
  expect(sent.map(({ body }) => body)).toEqual([
    { old: "invented password", new: "another password" },
    { old: "invented password", new: "another password", code: "123456" },
  ]);
  expect(shown()).toContain(text("password.changed"));
});

it("says at the field that the address of ntfy takes no query", async () => {
  serveInvented();
  await show(<Settings {...SESSION} tab="told" />);
  await click(text("notices.add"));
  await answer(text("notices.ntfy"));
  type(field(text("notices.ntfy.topic"), dialog()), "backups");
  type(field(text("notices.ntfy.url"), dialog()), "https://ntfy.example.com/?auth=abc");
  await answer(text("save"));
  expect(dialog().textContent).toContain(text("notices.ntfy.query"));
  expect(field(text("notices.ntfy.url"), dialog()).getAttribute("aria-invalid")).toBe("true");
  type(field(text("notices.ntfy.url"), dialog()), "https://ntfy.example.com");
  await answer(text("save"));
  await showPassword();
  expect(document.querySelector("dialog")).toBeNull();
});
