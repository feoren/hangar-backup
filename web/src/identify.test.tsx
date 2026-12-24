// The password, and the code, that the server asks for before protection is taken away or somebody
// gets access; and what is said where it refuses.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ActivityPage } from "./ActivityPage";
import { fetchFolder, tryDownload } from "./api";
import { App } from "./App";
import { inSeconds } from "./format";
import { EditJob } from "./JobForm";
import { Members } from "./Members";
import { NoticeCard } from "./NoticeCard";
import { SecondCopy } from "./SecondCopy";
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

const PASSWORD = "correct horse battery";

beforeEach(() => {
  history.replaceState(null, "", "/");
  localStorage.clear();
  sessionStorage.clear();
});
afterEach(() => {
  vi.useRealTimers();
  clear();
});

const dialogs = () => [...document.querySelectorAll("dialog")];
/** The one in front. */
const dialog = () => {
  const last = dialogs().at(-1);
  if (!last) throw new Error("no dialog");
  return last;
};
const title = () => dialog().querySelector("h2")?.textContent;
async function press(element: HTMLElement | null | undefined) {
  if (!element) throw new Error("nothing to press");
  act(() => {
    element.click();
  });
  await settle();
}
const answer = (label: string) =>
  press([...dialog().querySelectorAll("button")].find((one) => one.textContent === label));
function field(label: string): HTMLInputElement {
  const found = [...dialog().querySelectorAll("label")].find((one) => one.textContent === label);
  const input = found && document.getElementById(found.htmlFor);
  if (!(input instanceof HTMLInputElement)) throw new Error(`no field ${label}`);
  return input;
}
const byLabel = (label: string): HTMLInputElement => {
  const found = [...document.querySelectorAll("label")].find((one) => one.textContent === label);
  const input = found && document.getElementById(found.htmlFor);
  if (!(input instanceof HTMLInputElement)) throw new Error(`no field ${label}`);
  return input;
};
const said = () => dialog().querySelector("[role=alert]")?.textContent;
const paused = (seconds: number) =>
  Response.json(
    { code: "code_paused" },
    { status: 429, headers: { "retry-after": String(seconds) } },
  );

describe("adding a user", () => {
  async function fill(name: string) {
    await click(text("members.add"));
    type(field(text("name")), name);
    await answer(text("members.invite.make"));
  }

  it("tells what is wrong with the name before it asks for the password", async () => {
    serveInvented({ members: true });
    await show(<Members />);
    await fill("Mara");
    expect(dialogs()).toHaveLength(1);
    expect(said()).toBe(text("members.error.name"));
  });

  it("asks for the password, and what was typed stays for whoever says no", async () => {
    serveInvented({ members: true });
    await show(<Members />);
    await fill("Ida");
    expect(sent.at(-1)?.body).toEqual({ name: "Ida", devices: [] });
    expect(title()).toBe(text("identify"));
    expect(said()).toBe("");
    await answer(text("cancel"));
    expect(dialogs()).toHaveLength(1);
    expect(field(text("name")).value).toBe("Ida");
    expect(said()).toBe("");
    expect(sent).toHaveLength(1);
    await answer(text("members.invite.make"));
    // Asked anew every time.
    expect(field(text("password.label")).value).toBe("");
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(sent.at(-1)?.body).toEqual({ name: "Ida", devices: [], password: PASSWORD });
    expect(dialogs()).toHaveLength(1);
    expect(title()).toBe(text("members.link", { name: "Ida" }));
  });

  it("asks for the code, too, and says when the next try is possible", async () => {
    let answers = [problem(403, "wrong_password"), problem(401, "code_needed"), paused(480)];
    serveInvented({ members: true }, ({ method, path }) =>
      method === "POST" && path === "/members" ? answers.shift() : undefined,
    );
    await show(<Members />);
    await fill("Ida");
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(said()).toBe("");
    type(field(text("factor.code")), "111 111");
    await answer(text("factor.confirm"));
    expect(said()).toBe(text("error.code_paused.after", { when: "in 8 minutes" }));
    // The recovery code that still works needs the same password.
    expect(field(text("password.label")).value).toBe(PASSWORD);
    answers = [];
    type(field(text("factor.code")), "4KTM-9QXW");
    await answer(text("factor.confirm"));
    expect(sent.at(-1)?.body).toEqual({
      name: "Ida",
      devices: [],
      password: PASSWORD,
      code: "4KTM-9QXW",
    });
    expect(title()).toBe(text("members.link", { name: "Ida" }));
  });

  it("asks for a wrong password again, and leaves other errors to the form", async () => {
    const answers = [
      problem(403, "wrong_password"),
      problem(403, "wrong_password"),
      problem(409, "name"),
    ];
    serveInvented({ members: true }, ({ method, path }) =>
      method === "POST" && path === "/members" ? answers.shift() : undefined,
    );
    await show(<Members />);
    await fill("Ida");
    type(field(text("password.label")), "wrong");
    await answer(text("factor.confirm"));
    expect(said()).toBe(text("error.wrong_password.again"));
    expect(field(text("password.label")).value).toBe("");
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(dialogs()).toHaveLength(1);
    expect(said()).toBe(text("members.error.name"));
    expect(field(text("name")).value).toBe("Ida");
  });
});

it("asks for the password only when a user gets more computers, and says what they can read", async () => {
  serveInvented({ members: true });
  await show(<Members />);
  const edit = () =>
    press(
      [...document.querySelectorAll<HTMLElement>(".members > li")]
        .find((one) => one.textContent.startsWith("Mara"))
        ?.querySelector<HTMLElement>(".more-items button"),
    );
  const box = () => dialog().querySelector<HTMLElement>("input[type=checkbox]");
  await edit();
  expect(dialog().textContent).toContain(text("members.devices.hint"));
  await press(box());
  await answer(text("save"));
  expect(dialogs()).toHaveLength(0);
  await edit();
  await press(box());
  await answer(text("save"));
  expect(title()).toBe(text("identify"));
  type(field(text("password.label")), PASSWORD);
  await answer(text("factor.confirm"));
  expect(dialogs()).toHaveLength(0);
  expect(sent.at(-1)?.body).toEqual({ name: "Mara", devices: [1, 2], password: PASSWORD });
});

describe("the second copy", () => {
  async function keep(days: string) {
    await click(text("edit"));
    type(field(text("copy2.keep")), days);
    await answer(text("save"));
  }

  it("asks for every other number of days, and says how long the old one still holds", async () => {
    serveInvented();
    await show(<SecondCopy />);
    // Not to be taken back before they have passed, so more days ask as well.
    await keep("60");
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(dialogs()).toHaveLength(0);
    await click(text("edit"));
    await answer(text("save"));
    expect(dialogs()).toHaveLength(0);
    await keep("7");
    expect(dialogs()).toHaveLength(2);
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(sent.at(-1)?.body).toEqual({
      target: { type: "folder" },
      keep_deleted_days: 7,
      password: PASSWORD,
    });
    expect(dialogs()).toHaveLength(0);
    const days = (count: number) => text("lock.days", { count });
    const [before, after] = text("copy2.lowering", {
      when: "|",
      before: days(60),
      after: days(7),
    }).split("|");
    expect(shown()).toContain(before);
    expect(shown()).toContain(after);
  });

  it("is switched off with the password in the same question", async () => {
    serveInvented();
    await show(<SecondCopy />);
    await click(text("switch_off"));
    expect(dialog().textContent).toContain(text("copy2.stop.text"));
    expect(sent).toEqual([]);
    type(field(text("password.label")), PASSWORD);
    await answer(text("switch_off"));
    expect(sent.at(-1)?.body).toMatchObject({ target: null, password: PASSWORD });
    expect(dialogs()).toHaveLength(0);
    expect(shown()).toContain(text("copy2.set_up"));
  });

  it("asks before the server talks to a first place, too", async () => {
    serveInvented();
    await fetch("/api/v1/copy", {
      method: "PUT",
      body: JSON.stringify({ target: null, keep_deleted_days: 30, password: PASSWORD }),
    });
    await show(<SecondCopy />);
    await click(text("copy2.set_up"));
    await answer(text("save"));
    expect(title()).toBe(text("identify"));
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(sent.at(-1)?.body).toMatchObject({ target: { type: "folder" }, password: PASSWORD });
    expect(dialogs()).toHaveLength(0);
  });
});

it("keeps a notice of who gets in until the password is shown", async () => {
  serveInvented();
  await show(<NoticeCard />);
  const label = text("notices.event.password_known");
  const box = () => {
    const found = [...document.querySelectorAll("label")].find((one) => one.textContent === label);
    return found?.querySelector("input");
  };
  await click(label);
  expect(title()).toBe(text("identify"));
  await answer(text("cancel"));
  expect(box()?.checked).toBe(true);
  expect(shown()).not.toContain(text("saved"));
  await click(label);
  type(field(text("password.label")), PASSWORD);
  await answer(text("factor.confirm"));
  expect(dialogs()).toHaveLength(0);
  expect(box()?.checked).toBe(false);
  expect(shown()).toContain(text("saved"));
  // Hearing of more needs none.
  await click(label);
  expect(dialogs()).toHaveLength(0);
  expect(box()?.checked).toBe(true);
});

describe("a channel the server does not know yet", () => {
  const add = async () => {
    await click(text("notices.add"));
    await answer(text("notices.webhook"));
    type(field(text("notices.webhook.url")), "https://hooks.example.org/new");
    await answer(text("save"));
  };

  it("is saved with the password, and stays typed for whoever says no", async () => {
    serveInvented();
    await show(<NoticeCard />);
    await add();
    expect(title()).toBe(text("identify"));
    await answer(text("cancel"));
    expect(dialogs()).toHaveLength(1);
    expect(field(text("notices.webhook.url")).value).toBe("https://hooks.example.org/new");
    await answer(text("save"));
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(dialogs()).toHaveLength(0);
    expect(sent.at(-1)?.body).toMatchObject({ password: PASSWORD });
    expect(shown()).toContain("https://hooks.example.org/new");
    // What is saved is free to try.
    await click(text("notices.test"));
    expect(sent.at(-1)?.path).toBe("/notices/test");
    expect(sent.at(-1)?.body).not.toHaveProperty("password");
    expect(dialogs()).toHaveLength(0);
    expect(shown()).toContain(text("notices.arrived"));
  });

  it("is tried only with the password, and not at all for whoever says no", async () => {
    serveInvented();
    await show(<NoticeCard />);
    // Taken out in another window meanwhile.
    await fetch("/api/v1/notices", {
      method: "PUT",
      body: JSON.stringify({
        channels: [],
        events: [],
        overdue_days: 3,
        language: "en",
        password: PASSWORD,
      }),
    });
    await click(text("notices.test"));
    expect(title()).toBe(text("identify"));
    await answer(text("cancel"));
    expect(shown()).not.toContain(text("notices.arrived"));
    await click(text("notices.test"));
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(sent.at(-1)).toMatchObject({ path: "/notices/test", body: { password: PASSWORD } });
    expect(dialogs()).toHaveLength(0);
    expect(shown()).toContain(text("notices.arrived"));
  });
});

it("asks when a missing backup is told later than before, and not when earlier", async () => {
  serveInvented();
  await show(<NoticeCard />);
  const days = () => {
    const select = document.querySelector<HTMLSelectElement>("[aria-labelledby=notices] select");
    if (!select) throw new Error("no choice of days");
    return select;
  };
  const choose = async (value: string) => {
    act(() => {
      days().value = value;
      days().dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
  };
  await choose("7");
  expect(title()).toBe(text("identify"));
  await answer(text("cancel"));
  expect(days().value).toBe("3");
  await choose("2");
  expect(dialogs()).toHaveLength(0);
  expect(days().value).toBe("2");
});

describe("a job that keeps fewer backups", () => {
  const save = () =>
    press([...document.querySelectorAll("button")].find((one) => one.textContent === text("save")));
  const keepLast = (value: string) => {
    type(byLabel(text("retention.last")), value);
  };

  it("is saved with the password, and going back leaves the form as it was", async () => {
    history.replaceState(null, "", "/jobs/1/edit");
    serveInvented();
    await show(<EditJob id={1} />);
    type(byLabel(text("name")), "Papers");
    keepLast("2");
    await save();
    expect(title()).toBe(text("identify"));
    expect(sent.at(-1)?.body).not.toHaveProperty("password");
    await answer(text("cancel"));
    expect(byLabel(text("name")).value).toBe("Papers");
    expect(location.pathname).toBe("/jobs/1/edit");
    await save();
    type(field(text("password.label")), PASSWORD);
    await answer(text("factor.confirm"));
    expect(sent.at(-1)?.body).toMatchObject({
      name: "Papers",
      retention: { keep_last: 2 },
      password: PASSWORD,
    });
    expect(location.pathname).toBe("/jobs/1");
  });

  it("asks nothing when it keeps as many or more", async () => {
    history.replaceState(null, "", "/jobs/1/edit");
    serveInvented();
    await show(<EditJob id={1} />);
    keepLast("40");
    await save();
    expect(dialogs()).toHaveLength(0);
    expect(location.pathname).toBe("/jobs/1");
  });
});

describe("signing in and setting up", () => {
  const byId = (id: string) => {
    const found = document.getElementById(id);
    if (!(found instanceof HTMLInputElement)) throw new Error(`no field ${id}`);
    return found;
  };
  async function submit() {
    act(() => {
      document.querySelector("form")?.requestSubmit();
    });
    await settle();
  }
  const serveState = (state: string, answers: Record<string, () => Response>) => {
    serve(({ path }) =>
      path === "/session"
        ? Response.json({ state, server_version: null, recovery_key_saved: true })
        : answers[path]?.(),
    );
  };

  it("says what still works while the code is paused", async () => {
    const answers = [problem(401, "code_needed"), paused(60)];
    serveState("signed_out", { "/login": () => answers.shift() ?? problem(500, "internal") });
    await show(<App />);
    type(byId("password"), PASSWORD);
    await submit();
    type(byId("code"), "111111");
    await submit();
    expect(document.getElementById("form-error")?.textContent).toBe(
      text("error.code_paused.after", { when: "in 60 seconds" }),
    );
    expect(document.activeElement).toBe(byId("code"));
  });

  it("asks for a better password where everybody tries this one first", async () => {
    serveState("setup", { "/setup": () => problem(422, "password_common") });
    await show(<App />);
    type(byId("code"), "ABCD");
    type(byId("password"), "password123");
    type(byId("repeated"), "password123");
    await submit();
    expect(document.getElementById("form-error")?.textContent).toBe(text("error.password_common"));
    expect(document.activeElement).toBe(byId("password"));
  });
});

it("says how long a pause is in units somebody can picture", () => {
  expect([40, 60, 91, 3_600, 5_400].map(inSeconds)).toEqual([
    "in 40 seconds",
    "in 60 seconds",
    "in 2 minutes",
    "in 60 minutes",
    "in 2 hours",
  ]);
});

describe("a busy server", () => {
  const busy = (seconds: number) =>
    Response.json({ code: "busy" }, { status: 503, headers: { "retry-after": String(seconds) } });
  const folder = () => Response.json({ entries: [], next: null });

  it("is asked again by itself after a short while", async () => {
    vi.useFakeTimers();
    let questions = 0;
    serve(() => ((questions += 1) < 3 ? busy(1) : folder()));
    const answered = fetchFolder(1, null, null);
    await vi.advanceTimersByTimeAsync(900);
    expect(questions).toBe(1);
    await vi.advanceTimersByTimeAsync(2_000);
    expect((await answered).ok).toBe(true);
    expect(questions).toBe(3);
  });

  it("is not asked for ever, and not when it names a long while", async () => {
    vi.useFakeTimers();
    let questions = 0;
    let seconds = 1;
    serve(() => ((questions += 1), busy(seconds)));
    const answered = fetchFolder(1, null, null);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(await answered).toMatchObject({ ok: false, error: "busy" });
    expect(questions).toBe(3);
    seconds = 30;
    expect(await tryDownload("/api/v1/snapshots/1/file?path=a")).toMatchObject({ error: "busy" });
    expect(questions).toBe(4);
  });

  it("is left alone once nobody waits for the download any more", async () => {
    vi.useFakeTimers();
    let questions = 0;
    serve(() => ((questions += 1), busy(1)));
    const waiting = new AbortController();
    const answered = tryDownload("/api/v1/snapshots/1/file?path=a", waiting.signal);
    await vi.advanceTimersByTimeAsync(100);
    waiting.abort();
    await vi.advanceTimersByTimeAsync(5_000);
    await answered;
    expect(questions).toBe(1);
  });
});

it("tells apart whether wrong codes or none came after the right password", async () => {
  const deed = {
    at: 1_700_000_000,
    role: "admin",
    member: null,
    about: null,
    deed: "code_missing",
  };
  serve(({ path }) =>
    path.startsWith("/activity")
      ? Response.json([
          { ...deed, id: 2, count: 5 },
          { ...deed, id: 1, count: null },
        ])
      : undefined,
  );
  await show(<ActivityPage />);
  const rows = [...document.querySelectorAll(".deeds .row-what")].map((one) => one.textContent);
  expect(rows).toEqual([text("deed.code_missing.wrong", { count: 5 }), text("deed.code_missing")]);
});
