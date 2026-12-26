// What the server says of a boot stick: who did something, what is told, the disk it wrote; and what
// happens when a password that was asked for again is refused.

import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import people from "../../crates/hangar-backup-protocol/src/people.rs?raw";
import watch from "../../crates/hangar-backup-protocol/src/watch.rs?raw";
import { ActivityPage } from "./ActivityPage";
import { bytes } from "./format";
import { LockPeriod } from "./LockPeriod";
import { NoticeCard } from "./NoticeCard";
import { ACTORS, DEEDS, fetchActivity } from "./people";
import { RescuePage } from "./RescuePage";
import { RestorePage } from "./RestorePage";
import { History } from "./Runs";
import { SecondFactorCard } from "./SecondFactor";
import { Settings } from "./Settings";
import {
  clear,
  click,
  problem,
  sent,
  serve,
  serveInvented,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";
import { fetchNotices, NOTICE_EVENTS } from "./watch";

beforeEach(() => {
  history.replaceState(null, "", "/");
  localStorage.clear();
});
afterEach(clear);

/** The values of an enum of the protocol, as they are sent. */
function valuesOf(source: string, name: string): string[] {
  const body = new RegExp(`pub enum ${name} \\{([^}]*)\\}`).exec(source)?.[1] ?? "";
  return [...body.matchAll(/^ {4}([A-Z]\w*),$/gm)].map(([, value = ""]) =>
    value.replace(/(?!^)([A-Z])/g, "_$1").toLowerCase(),
  );
}

it("knows everybody, every deed and every notice of the protocol", () => {
  expect([...ACTORS]).toEqual(valuesOf(people, "Actor"));
  expect([...DEEDS].sort()).toEqual(valuesOf(people, "Deed").sort());
  // These two are never among those to choose.
  const chosen = valuesOf(watch, "NoticeEvent").filter(
    (event) => event !== "notices_changed" && event !== "weekly",
  );
  expect([...NOTICE_EVENTS].sort()).toEqual(chosen.sort());
});

describe("the activity", () => {
  // As the server sends them: without an address there is no such field.
  const entry = { member: null, about: "Office PC", count: null };
  const DEEDS_OF_A_STICK = [
    { ...entry, id: 3, at: 1_700_000_300, role: "stick", deed: "rescue_read" },
    {
      ...entry,
      id: 2,
      at: 1_700_000_200,
      role: "stick",
      deed: "rescue_session",
      address: "192.0.2.44",
    },
    { ...entry, id: 1, at: 1_700_000_100, role: "admin", deed: "rescue_code" },
  ];

  it("names the boot stick as the one who did it, with its address", async () => {
    serve(({ path }) =>
      path.startsWith("/activity") ? Response.json(DEEDS_OF_A_STICK) : undefined,
    );
    const answer = await fetchActivity(null);
    expect(answer.ok && answer.value.map(({ role, address }) => [role, address])).toEqual([
      ["stick", null],
      ["stick", "192.0.2.44"],
      ["admin", null],
    ]);
    await show(<ActivityPage />);
    const who = [...document.querySelectorAll(".deeds .row-state")].map((one) => one.textContent);
    expect(who).toEqual([
      text("rescue"),
      `${text("rescue")}${text("activity.address", { address: "192.0.2.44" })}`,
      text("admin"),
    ]);
  });
});

describe("the notices", () => {
  /** Nobody ends such a notice in passing. */
  const confirm = async () => {
    const password = document.querySelector<HTMLInputElement>("dialog input[type=password]");
    if (!password) throw new Error("no password asked for");
    type(password, "correct horse battery");
    await click(text("factor.confirm"));
  };

  it("tell of a code that was used, and can be told not to", async () => {
    serveInvented();
    const answer = await fetchNotices();
    expect(answer.ok && answer.value.events).toContain("rescue_used");
    await show(<NoticeCard />);
    await click(text("notices.event.rescue_used"));
    await confirm();
    const events = NOTICE_EVENTS.filter((event) => event !== "rescue_used");
    expect(sent.at(-1)).toMatchObject({ method: "PUT", path: "/notices", body: { events } });
    await click(text("notices.event.rescue_used"));
    expect(sent.at(-1)).toMatchObject({ body: { events: [...NOTICE_EVENTS] } });
  });

  it("turns off and on a whole group, and says when only a part of it is on", async () => {
    serveInvented();
    await show(<NoticeCard />);
    const group = () =>
      [...document.querySelectorAll<HTMLInputElement>(".event-group > label input")].at(-1);
    expect(group()).toMatchObject({ checked: true, indeterminate: false });
    await click(text("notices.event.rescue_used"));
    await confirm();
    expect(group()).toMatchObject({ checked: false, indeterminate: true });
    await click(text("notices.group.access"));
    expect(sent.at(-1)).toMatchObject({ body: { events: [...NOTICE_EVENTS] } });
    await click(text("notices.group.access"));
    await confirm();
    const access = ["rescue_code", "rescue_used", "password_known", "member_added"];
    access.push("member_access", "device_added", "passkey_added", "share_created");
    const events = NOTICE_EVENTS.filter((event) => !access.includes(event));
    expect(sent.at(-1)).toMatchObject({ path: "/notices", body: { events } });
    expect(group()).toMatchObject({ checked: false, indeterminate: false });
  });
});

describe("the disk a boot stick wrote", () => {
  const SIZE = 1_000_204_886_016;
  const RESTORE = {
    id: 12,
    snapshot_id: 1,
    job_name: "Whole computer",
    snapshot_at: 1_700_000_000,
    device_id: 1,
    device_name: "Office PC",
    ordered_at: 1_700_000_100,
    state: "succeeded",
    kept: 0,
    progress: null,
    rescue: true,
  };
  const target = (serial: string) => text("restore.disk", { size: bytes(SIZE), serial });
  const serveRestores = (...restores: object[]) => {
    serveInvented({}, ({ path }) => {
      if (path === "/restores") return Response.json(restores);
      if (path === "/restores/12") return Response.json(restores[0]);
      if (path !== "/commands/12") return undefined;
      const result = { result: "restored", files: 1, bytes: SIZE, kept: 0, failed: 0 };
      return Response.json({ id: 12, result: { ...result, warnings: [] } });
    });
  };

  it("stands in the history and on the page of the restore", async () => {
    const written = { ...RESTORE, rescue_disk: { serial: "  KS24A0071836", bytes: SIZE } };
    // Until the stick says how it went, there is no such field.
    serveRestores(written, { ...RESTORE, id: 13, state: "running" });
    await show(<History />);
    const rows = [...document.querySelectorAll(".restores .row")];
    expect(rows.map((row) => row.querySelector(".target-disk")?.textContent)).toEqual([
      target("KS24A0071836"),
      undefined,
    ]);
    clear();
    await show(<RestorePage id={12} />);
    expect(shown()).toContain(target("KS24A0071836"));
  });

  it("is only text, whatever it says about itself", async () => {
    const serial = "<img src=x onerror=alert(1)>{size}\u202egpj";
    serveRestores({ ...RESTORE, rescue_disk: { serial, bytes: SIZE } });
    for (const page of [<History key="history" />, <RestorePage key="restore" id={12} />]) {
      await show(page);
      const said = document.querySelector(".target-disk");
      expect(said?.textContent).toBe(target("<img src=x onerror=alert(1)>{size}\ufffdgpj"));
      expect(said?.children).toHaveLength(0);
      expect(document.querySelector("img[src=x]")).toBeNull();
      clear();
    }
  });
});

describe("a password that is refused where it is asked for again", () => {
  const SESSION = {
    session: {
      state: "signed_in",
      serverVersion: "0.2.0",
      recoveryKeySaved: false,
      role: "admin",
      name: null,
      hasMembers: false,
    },
    refresh: () => Promise.resolve(),
  } as const;
  const PASSWORD = "invented password";

  const password = () => {
    const field = document.querySelector<HTMLInputElement>('[autocomplete="current-password"]');
    if (!field) throw new Error("no password");
    return field;
  };
  const code = () => document.querySelector<HTMLInputElement>('[autocomplete="one-time-code"]');
  const submit = async () => {
    act(() => {
      password().form?.requestSubmit();
    });
    await settle();
  };
  const fill = (kind: string, value: string) => {
    for (const field of document.querySelectorAll<HTMLInputElement>(`[autocomplete="${kind}"]`)) {
      type(field, value);
    }
  };

  interface Place {
    name: string;
    page: ReactNode;
    path: string;
    open: () => Promise<void>;
    /** Whether the code only shows up once the server asks for it. */
    asksForCode: boolean;
  }
  const PLACES: Place[] = [
    {
      name: "a rescue code",
      page: <RescuePage id={1} />,
      path: "/devices/1/rescue",
      open: () => click(text("rescue.code.make")),
      asksForCode: true,
    },
    {
      name: "a longer lock period",
      page: <LockPeriod />,
      path: "/lock",
      open: () => click(text("lock.start")),
      asksForCode: true,
    },
    {
      name: "the recovery key",
      page: <Settings {...SESSION} tab="safe" />,
      path: "/recovery-key",
      open: () => Promise.resolve(),
      asksForCode: true,
    },
    {
      name: "a new password",
      page: (
        <Settings
          {...SESSION}
          session={{ ...SESSION.session, recoveryKeySaved: true }}
          tab="access"
        />
      ),
      path: "/password",
      open: async () => {
        await click(text("password.change"));
        fill("new-password", "another password");
      },
      asksForCode: true,
    },
    {
      name: "switching the second factor on",
      page: <SecondFactorCard />,
      path: "/second-factor/begin",
      open: () => click(text("factor.enable")),
      asksForCode: false,
    },
    {
      name: "switching the second factor off",
      page: <SecondFactorCard />,
      path: "/second-factor/disable",
      open: async () => {
        await click(text("switch_off"));
        fill("one-time-code", "123456");
      },
      asksForCode: false,
    },
  ];

  it.each(PLACES)("is asked for once more: $name", async ({ page, path, open, asksForCode }) => {
    const answers = asksForCode
      ? [problem(401, "code_needed"), problem(403, "wrong_password")]
      : [problem(403, "wrong_password")];
    serveInvented({ disks: true }, (request) => {
      if (request.method !== "GET" && request.path === path) return answers.shift();
      return request.path === "/second-factor" && path.endsWith("/disable")
        ? Response.json({ enabled: true, recovery_codes_left: 9 })
        : undefined;
    });
    await show(page);
    await open();
    type(password(), PASSWORD);
    await submit();
    if (asksForCode) {
      expect(password().value).toBe(PASSWORD);
      fill("one-time-code", "123456");
      await submit();
    }
    // What to do now, and the place to do it: empty and with the focus.
    const alerts = [...document.querySelectorAll("[role=alert]")].map((one) => one.textContent);
    expect(alerts).toContain(text("error.wrong_password.again"));
    expect(shown()).not.toContain(text("error.wrong_password"));
    expect(password().value).toBe("");
    expect(document.activeElement).toBe(password());
    // A code may be used up by now. Where the server has to ask for it, it does so again.
    expect(code()?.value).toBe(path.endsWith("/disable") ? "" : undefined);

    type(password(), "the new password");
    fill("one-time-code", "654321");
    await submit();
    const last = sent.filter((request) => request.path === path).at(-1);
    expect(JSON.stringify(last?.body)).toContain("the new password");
    expect(shown()).not.toContain(text("error.wrong_password.again"));
  });

  it("is asked for when a shorter lock period has become a longer one meanwhile", async () => {
    let days = 30;
    const status = () => Response.json({ days, lowering: null, locked: 0 });
    serve(({ method, path }) => {
      if (path !== "/lock") return undefined;
      return method === "GET" ? status() : problem(403, "wrong_password");
    });
    await show(<LockPeriod />);
    const field = document.querySelector<HTMLInputElement>(".lock-form input");
    if (!field) throw new Error("no field");
    type(field, "14");
    await click(text("lock.change"));
    expect(document.querySelector("dialog [type=password]")).toBeNull();
    days = 7;
    act(() => {
      document.querySelector<HTMLButtonElement>("dialog [type=submit]")?.click();
    });
    await settle();
    expect(document.querySelector("dialog h2")?.textContent).toBe(
      text("lock.raise.title", { days: text("lock.days", { count: 14 }) }),
    );
    expect(password().value).toBe("");
  });
});
