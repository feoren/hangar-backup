// The lock period and computers that were detached, against the invented server.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { DevicePage, DeviceSettingsPage } from "./DevicePage";
import { date } from "./format";
import { LockPeriod } from "./LockPeriod";
import { NoticeCard } from "./NoticeCard";
import { History, JobPage } from "./Runs";
import {
  asked,
  clear,
  click,
  problem,
  sent,
  serveInvented,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";

const DAY_MS = 86_400_000;

beforeEach(() => {
  history.replaceState(null, "", "/");
  localStorage.clear();
});
afterEach(clear);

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
const answer = (label: string) =>
  press([...dialog().querySelectorAll("button")].find((button) => button.textContent === label));

describe("the lock period", () => {
  /** The password that a longer period asks for. */
  async function identify() {
    const field = dialog().querySelector<HTMLInputElement>("[type=password]");
    if (!field) throw new Error("no password");
    type(field, "a good password");
    await settle();
  }
  async function wish(days: string, button: string) {
    const input = document.querySelector<HTMLInputElement>(".lock-form input");
    if (!input) throw new Error("no field");
    type(input, days);
    await click(button);
  }

  it("asks before it is switched on and says that nobody can delete then", async () => {
    serveInvented();
    await show(<LockPeriod />);
    expect(shown()).toContain(text("lock.disk"));
    await wish("14", text("lock.start"));
    expect(dialog().textContent).toContain(
      text("lock.raise.text", { days: text("lock.days", { count: 14 }) }),
    );
    expect(sent).toEqual([]);
    expect(dialog().querySelector<HTMLButtonElement>("[type=submit]")?.disabled).toBe(true);
    await identify();
    await answer(text("lock.start"));
    expect(sent.at(-1)).toMatchObject({
      method: "PUT",
      path: "/lock",
      body: { days: 14, password: "a good password" },
    });
    expect(shown()).toContain(text("lock.on", { days: text("lock.days", { count: 14 }) }));
  });

  it("takes only 1 to 365 days", async () => {
    serveInvented();
    await show(<LockPeriod />);
    for (const days of ["0", "366", "-1", "x"]) {
      await wish(days, text("lock.start"));
      expect(shown()).toContain(text("error.lock"));
      expect(document.querySelector("dialog")).toBeNull();
    }
    expect(sent).toEqual([]);
  });

  it("asks before it gets longer", async () => {
    serveInvented({ lockDays: 7 });
    await show(<LockPeriod />);
    await wish("30", text("lock.change"));
    expect(dialog().textContent).toContain(text("lock.raise.title"));
    await identify();
    await answer(text("lock.raise"));
    expect(shown()).toContain(text("lock.on", { days: text("lock.days", { count: 30 }) }));
  });

  it("asks for the code, too, where the second factor is on", async () => {
    serveInvented({ lockDays: 7 }, ({ path, body }) =>
      path === "/lock" && body !== null && !JSON.stringify(body).includes("code")
        ? problem(401, "code_needed")
        : undefined,
    );
    await show(<LockPeriod />);
    await wish("30", text("lock.change"));
    await identify();
    await answer(text("lock.raise"));
    const code = dialog().querySelector<HTMLInputElement>('[autocomplete="one-time-code"]');
    if (!code) throw new Error("no code");
    expect(dialog().querySelector("[role=alert]")?.textContent).toBe("");
    type(code, "123456");
    await answer(text("lock.raise"));
    expect(sent.at(-1)?.body).toEqual({ days: 30, password: "a good password", code: "123456" });
    expect(shown()).toContain(text("lock.on", { days: text("lock.days", { count: 30 }) }));
  });

  it("shows from when on a shorter one counts, and takes it back", async () => {
    serveInvented({ lockDays: 7 });
    await show(<LockPeriod />);
    await wish("2", text("lock.change"));
    const when = date(Date.now() + 7 * DAY_MS);
    expect(dialog().textContent).toContain(when);
    await answer(text("lock.ask"));
    const waiting = text("lock.lower_from", { when, days: text("lock.days", { count: 2 }) });
    expect(document.querySelector("[role=status]")?.textContent).toBe(waiting);
    expect(shown()).toContain(text("lock.on", { days: text("lock.days", { count: 7 }) }));
    await click(text("lock.withdraw"));
    expect(sent.at(-1)).toMatchObject({ method: "DELETE", path: "/lock/lowering" });
    expect(shown()).not.toContain(waiting);
  });

  it("is switched off only after the present period", async () => {
    serveInvented({ lockDays: 7 });
    await show(<LockPeriod />);
    await click(text("switch_off"));
    expect(dialog().textContent).toContain(text("lock.off.title"));
    await answer(text("lock.ask"));
    expect(sent.at(-1)?.body).toEqual({ days: null });
    expect(shown()).toContain(text("lock.off_from", { when: date(Date.now() + 7 * DAY_MS) }));
  });
});

describe("a locked backup", () => {
  it("shows until when and cannot be chosen for deleting", async () => {
    serveInvented({ lockDays: 365 });
    await show(<History />);
    expect(document.querySelector(".row .kept")?.textContent).toContain(
      text("lock.mark", { when: "" }).trim(),
    );
    const remove = [...document.querySelectorAll<HTMLElement>(".row button")].find((one) =>
      one.textContent.startsWith(text("backup.remove")),
    );
    expect(remove?.getAttribute("aria-disabled")).toBe("true");
    expect(remove?.textContent).toContain(text("lock.why", { when: "|" }).split("|")[1]);
    await press(remove);
    expect(document.querySelector("dialog")).toBeNull();
    const boxes = [...document.querySelectorAll<HTMLInputElement>(".row .pick input")];
    expect(boxes.length).toBeGreaterThan(0);
    expect(boxes.every((box) => box.disabled)).toBe(true);
    expect(sent).toEqual([]);
  });

  it("keeps its job, and the message says until when", async () => {
    serveInvented({ lockDays: 30 });
    await show(<JobPage id={5} />);
    await click(text("job.remove.short"));
    await answer(text("remove"));
    expect(asked.at(-1)).toMatchObject({ method: "DELETE", path: "/jobs/5", status: 409 });
    expect(dialog().querySelector("[role=alert]")?.textContent).toMatch(
      new RegExp(text("error.locked.until", { when: ".*20\\d\\d.*" })),
    );
    expect(dialog().querySelector<HTMLButtonElement>("button.danger")?.disabled).toBe(true);
  });
});

describe("detaching a computer", () => {
  it("is offered where the lock period forbids to remove it", async () => {
    serveInvented({ lockDays: 30 });
    await show(<DeviceSettingsPage id={2} />);
    await click(text("device.remove.short"));
    await answer(text("remove"));
    expect(dialog().textContent).toContain(text("detach.instead"));
    await answer(text("detach"));
    expect(dialog().textContent).toContain(text("detach.text"));
    await answer(text("detach"));
    expect(sent.at(-1)).toMatchObject({ method: "DELETE", path: "/devices/2/access" });
    expect(document.querySelector("dialog")).toBeNull();
    expect(shown()).toContain(text("detached.text"));
    expect(shown()).toContain(text("device.detached"));
    // Nothing that needs its agent is offered any more; its backups are still there.
    const offered = () => [...document.querySelectorAll("button, a")].map((one) => one.textContent);
    expect(offered()).not.toContain(text("detach"));
    await show(<DevicePage id={2} />);
    expect(offered()).not.toContain(text("job.new"));
    expect(offered()).not.toContain(text("run.start"));
    expect(shown()).toContain("Family files");
  });

  it("removes a computer without locked backups as before", async () => {
    serveInvented();
    await show(<DeviceSettingsPage id={2} />);
    await click(text("device.remove.short"));
    await answer(text("remove"));
    expect(sent.at(-1)).toMatchObject({ method: "DELETE", path: "/devices/2" });
    expect(location.pathname).toBe("/");
  });
});

it("offers both new notices", async () => {
  serveInvented();
  await show(<NoticeCard />);
  expect(shown()).toContain(text("notices.event.lock_lowering"));
  expect(shown()).toContain(text("notices.event.clock_jumped"));
});
