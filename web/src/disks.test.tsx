// Whole disks (ADR 0005): choosing one, its three ways back, and the boot stick.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { fetchJobs, fetchRuns } from "./api";
import { App } from "./App";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { confirms, rescueRelease, wordsFor, type Disk } from "./disks";
import { releaseDrafts } from "./draft";
import { EditJob, NewJob } from "./JobForm";
import { MovePage } from "./MovePage";
import { RescuePage } from "./RescuePage";
import { RestorePage } from "./RestorePage";
import { imageAddress, parseRoute, rescueAddress } from "./router";
import { SnapshotPage } from "./SnapshotPage";
import {
  asked,
  clear,
  click,
  DEVICE,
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

const MARLIN = { serial: "ML7730019", bytes: 2_000_398_934_016 };

beforeEach(() => {
  history.replaceState(null, "", "/");
  sessionStorage.clear();
});
afterEach(() => {
  releaseDrafts();
  clear();
});

const button = (label: string) =>
  [...document.querySelectorAll("button")].find((one) => one.textContent === label);
/** The field with this label. */
const labelled = (label: string) => {
  const found = [...document.querySelectorAll("label")].find((one) =>
    one.textContent.startsWith(label),
  );
  const field = found?.control ?? found?.querySelector("input");
  if (!(field instanceof HTMLInputElement)) throw new Error(`no field: ${label}`);
  return field;
};
/** The newest backup of the whole disk. */
async function diskRun(): Promise<number> {
  const runs = await fetchRuns({ job: 6, before: null });
  const newest = runs.ok ? runs.value[0] : undefined;
  if (!newest) throw new Error("no backup of a disk");
  return newest.id;
}

function disk(model: string, serial: string, path = serial): Disk {
  return {
    path,
    model,
    id: { serial, bytes: 1000 },
    removable: false,
    system: false,
    partitions: [],
    noBackup: null,
    noRestore: null,
  };
}

describe("the words that confirm a disk", () => {
  it("are its model or the end of its serial number", () => {
    const one = disk("Marlin SSD 2TB", "ML7730019");
    const words = wordsFor(one, [one, disk("Kestrel", "KS1")]);
    expect(words).toEqual({ model: "Marlin SSD 2TB", serial: "0019" });
    for (const typed of ["0019", " marlin ssd  2tb "]) expect(confirms(typed, words)).toBe(true);
    for (const typed of ["", " ", "019", "Marlin", "Kestrel"]) {
      expect(confirms(typed, words), typed).toBe(false);
    }
  });

  it("never fit a second disk of the same computer", () => {
    const one = disk("Marlin HDD 4TB", "ML4410872");
    const twin = disk("marlin hdd 4tb", "ML9990872");
    const words = wordsFor(one, [one, twin]);
    expect(words).toEqual({ model: null, serial: "ML4410872" });
    expect(confirms("Marlin HDD 4TB", words)).toBe(false);
    expect(confirms("0872", words)).toBe(false);
  });
});

it("keeps the partition and the path in the address", () => {
  const path = "Users/ü & b/100% #1";
  expect(parseRoute(imageAddress(8, 3, path))).toEqual({
    page: "snapshot",
    id: 8,
    path,
    partition: 3,
  });
  expect(parseRoute(imageAddress(8, 3, null))).toMatchObject({ path: null, partition: 3 });
  expect(parseRoute(rescueAddress(1))).toEqual({ page: "rescue", id: 1 });
  expect(rescueRelease("0.2.0")).toBe(
    "https://github.com/feoren/hangar-backup/releases/tag/v0.2.0",
  );
});

describe("a job of a whole disk", () => {
  it("is made with the disk that was chosen, and says why another one cannot be", async () => {
    serveInvented();
    await show(<NewJob deviceId={1} />);
    await click(text("disk"));
    expect(shown()).toContain(text("disk.no.no_identity"));
    expect(shown()).toContain(text("disk.note.bitlocker"));
    expect(button(text("job.create"))?.disabled).toBe(true);
    expect(shown()).toContain(text("job.missing.disk"));
    expect(document.querySelectorAll(".disks input[type=radio]")).toHaveLength(3);
    await click("Kestrel SSD 1TB");
    await click(text("job.create"));
    expect(sent.at(-1)).toMatchObject({
      path: "/devices/1/jobs",
      body: {
        name: "Kestrel SSD 1TB",
        paths: [],
        excludes: [],
        image: {
          source: "\\\\.\\PhysicalDrive0",
          disk: { serial: "KS24A0071836", bytes: 1_000_204_886_016 },
        },
      },
    });
  });

  it("keeps its disk when it is edited, and offers no other", async () => {
    serveInvented({ disks: true });
    await show(<EditJob id={6} />);
    expect(shown()).toContain(text("disk.fixed"));
    expect(shown()).toContain("KS24A0071836");
    expect(button(text("disk.other"))).toBeUndefined();
    expect(asked.some(({ path }) => path.endsWith("/disks"))).toBe(false);
    type(labelled(text("name")), "Everything");
    await click(text("save"));
    expect(sent.at(-1)).toMatchObject({
      path: "/jobs/6",
      body: {
        name: "Everything",
        image: { disk: { serial: "KS24A0071836", bytes: 1_000_204_886_016 } },
      },
    });
    const jobs = await fetchJobs();
    expect(jobs.ok && jobs.value.find(({ id }) => id === 6)?.image?.disk?.serial).toBe(
      "KS24A0071836",
    );
  });

  const offered = async (device: object) => {
    serve(({ path }) =>
      path === "/devices" ? Response.json([{ ...DEVICE, ...device }]) : undefined,
    );
    await show(<NewJob deviceId={1} />);
    return document.querySelector<HTMLInputElement>(`.content-choices label:nth-of-type(2) input`);
  };

  it("cannot be chosen before the program on the computer is updated", async () => {
    expect((await offered({ can_image: true }))?.disabled).toBe(true);
    expect(shown()).toContain(text("disk.needs_update"));
  });

  it("is not offered on macOS", async () => {
    await offered({ platform: "macos", can_image: true, can_disks: true });
    expect(shown()).not.toContain(text("disk"));
    expect(shown()).not.toContain(text("disk.needs_update"));
  });

  it("says what is wrong when the computer names no disks", async () => {
    for (const [status, code, says] of [
      [504, "silent", "error.silent"],
      [409, "not_listed", "disk.not_listed"],
    ] as const) {
      serveInvented({}, ({ path }) =>
        path === "/devices/1/disks" ? problem(status, code) : undefined,
      );
      await show(<NewJob deviceId={1} />);
      await click(text("disk"));
      expect(document.querySelector("[role=alert] .error")?.textContent).toBe(text(says));
      expect(button(text("retry"))).toBeDefined();
      clear();
      sessionStorage.clear();
    }
  });
});

describe("a move to a new computer", () => {
  it("leaves a job of a whole disk behind, or takes it along turned off", async () => {
    serveInvented({ disks: true });
    await show(<MovePage id={1} />);
    await settle();
    const job = labelled("Whole computer");
    expect(job.checked).toBe(false);
    expect(shown()).toContain(text("disk.move"));
    // On its own: it has no folders that could be called something else over there.
    for (const one of ["Documents", "Photos"]) await click(one);
    act(() => {
      job.click();
    });
    await settle();
    expect(shown()).toContain(text("move.summary.disk", { jobs: "Whole computer" }));
    expect(shown()).not.toContain(text("move.summary.now", { jobs: "Whole computer" }));
    await click(text("move.submit"));
    expect(sent.at(-1)).toMatchObject({ path: "/devices/1/move", body: { jobs: [6] } });
    const jobs = await fetchJobs();
    const copy = jobs.ok ? jobs.value.find((one) => one.id !== 6 && one.image?.disk) : undefined;
    expect(copy).toMatchObject({ deviceId: 2, enabled: false });
  });
});

describe("a backup of a whole disk", () => {
  it("offers three ways", async () => {
    serveInvented({ disks: true });
    await show(<SnapshotPage id={await diskRun()} path={null} />);
    await settle();
    const headings = [...document.querySelectorAll("h2")].map((one) => one.textContent);
    expect(headings).toEqual([text("disk.files"), text("disk.write"), text("rescue.why")]);
    expect(document.querySelector('a[href="/devices/1/rescue"]')).not.toBeNull();
    // The largest one that can be opened stands first; the others say that they stay closed.
    expect(document.querySelector(".entries .entry-name")?.textContent).toContain("Windows");
    expect(shown()).toContain(text("disk.partition.ntfs"));
  });

  it("opens folders, names what cannot be read and saves the rest", async () => {
    serveInvented({ disks: true });
    const id = await diskRun();
    await show(<SnapshotPage id={id} path="Users/Office" partition={3} />);
    await settle();
    expect(shown()).toContain(text("disk.entry.encrypted"));
    const links = [...document.querySelectorAll<HTMLAnchorElement>(".entries a")].map((a) =>
      a.getAttribute("href"),
    );
    expect(links).toContain(`/backups/${String(id)}?partition=3&path=Users%2FOffice%2FDesktop`);
    expect(links.some((href) => href?.includes("Private.key"))).toBe(false);
    expect(
      links.some((href) => href?.includes("/image/zip?partition=3&path=Users%2FOffice%2FDesktop")),
    ).toBe(true);
    clear();
    await show(<SnapshotPage id={id} path="Windows/Fonts" partition={3} />);
    await settle();
    expect(document.querySelectorAll(".entry")).toHaveLength(100);
    await click(text("more"));
    expect(document.querySelectorAll(".entry")).toHaveLength(130);
    expect(button(text("more"))).toBeUndefined();
  });

  it("is written to another disk only once its name is typed", async () => {
    serveInvented({ disks: true });
    const id = await diskRun();
    await show(<SnapshotPage id={id} path={null} />);
    await settle();
    await click(text("disk.write.start"));
    const submit = () => button(text("disk.write.submit"));
    expect(shown()).toContain(text("disk.no.system.restore"));
    expect(document.querySelectorAll("dialog .disks input")).toHaveLength(1);
    expect(submit()?.disabled).toBe(true);
    await click("Marlin SSD 2TB");
    expect(document.querySelector(".disk-lost")?.textContent).toContain("Marlin SSD 2TB");
    expect(shown()).toContain(text("disk.write.larger"));
    expect(submit()?.disabled).toBe(true);
    type(labelled(text("disk.confirm")), "0018");
    expect(submit()?.disabled).toBe(true);
    type(labelled(text("disk.confirm")), "0019");
    expect(submit()?.disabled).toBe(false);
    await click(text("disk.write.submit"));
    expect(sent.at(-1)).toMatchObject({
      path: `/snapshots/${String(id)}/restore-image`,
      body: {
        device_id: 1,
        target: "\\\\.\\PhysicalDrive2",
        overwrite: true,
        disk: MARLIN,
      },
    });
    expect(location.pathname).toMatch(/^\/restores\/\d+$/);
  });

  it("asks again when another computer is chosen", async () => {
    serveInvented({ disks: true });
    await show(<SnapshotPage id={await diskRun()} path={null} />);
    await settle();
    await click(text("disk.write.start"));
    await click("Marlin SSD 2TB");
    type(labelled(text("disk.confirm")), "0019");
    const select = document.querySelector<HTMLSelectElement>("dialog select");
    if (!select) throw new Error("no computer to choose");
    expect([...select.options].map((one) => one.textContent)).not.toContain("MacBook Air");
    act(() => {
      select.value = "4";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
    expect(document.querySelector(".disk-lost")).toBeNull();
    expect(button(text("disk.write.submit"))?.disabled).toBe(true);
  });

  it("is closed to members", async () => {
    serveInvented({ disks: true });
    const id = await diskRun();
    for (const page of [
      `/backups/${String(id)}`,
      `/backups/${String(id)}?partition=3`,
      "/devices/1",
      "/devices/1/rescue",
    ]) {
      serveInvented({ disks: true, members: true, as: "Mara" });
      history.replaceState(null, "", page);
      await show(<App />);
      await settle();
      expect(
        asked.some(({ path }) => /\/(image|disks|rescue)/.test(path)),
        page,
      ).toBe(false);
      expect(shown()).not.toContain(text("disk.write"));
      expect(shown()).not.toContain(text("rescue.why"));
      expect(shown()).not.toContain(text("rescue.code.make"));
      clear();
    }
  });
});

describe("the boot stick", () => {
  it("is found on the page of the computer, where one looks in an emergency", async () => {
    serveInvented({ disks: true });
    await show(<DeviceSearchPage id={1} query="" />);
    expect(document.querySelector('a[href="/devices/1/rescue"]')).not.toBeNull();
    clear();
    await show(<DeviceSearchPage id={4} query="" />);
    expect(document.querySelector('a[href="/devices/4/rescue"]')).toBeNull();
  });

  it("gives a code for the password, in groups, and takes it back", async () => {
    serveInvented({ disks: true });
    await show(<RescuePage id={1} />);
    const release = document.querySelector('a[href$="/releases/tag/v0.2.0"]');
    expect(release?.getAttribute("rel")).toContain("noopener");
    expect(shown()).toContain("hangar-backup-rescue-amd64.iso");
    // The tests run on localhost, which no other computer reaches.
    expect(shown()).toContain(text("rescue.local"));
    await click(text("rescue.code.make"));
    type(labelled(text("password.label")), "correct horse");
    act(() => {
      document.querySelector<HTMLButtonElement>("dialog [type=submit]")?.click();
    });
    await settle();
    expect(sent.at(-1)).toMatchObject({
      method: "POST",
      path: "/devices/1/rescue",
      body: { password: "correct horse" },
    });
    expect(document.querySelectorAll(".rescue-code > span")).toHaveLength(8);
    expect(document.querySelector(".rescue-code")?.textContent).toMatch(/^(\w{4}-){7}\w{4}$/);
    await click(text("rescue.end"));
    act(() => {
      document.querySelector<HTMLButtonElement>("dialog .danger")?.click();
    });
    await settle();
    expect(sent.at(-1)).toMatchObject({ method: "DELETE", path: "/devices/1/rescue" });
    expect(document.querySelector(".rescue-code")).toBeNull();
    expect(shown()).toContain(text("rescue.ended"));
  });

  it("asks for the second factor when there is one", async () => {
    serveInvented({ disks: true }, ({ method, path, body }) =>
      method === "POST" &&
      path === "/devices/1/rescue" &&
      !(typeof body === "object" && body !== null && "code" in body)
        ? problem(401, "code_needed")
        : undefined,
    );
    await show(<RescuePage id={1} />);
    await click(text("rescue.code.make"));
    type(labelled(text("password.label")), "correct horse");
    const submit = () => {
      act(() => {
        document.querySelector<HTMLButtonElement>("dialog [type=submit]")?.click();
      });
      return settle();
    };
    await submit();
    expect(document.querySelector(".rescue-code")).toBeNull();
    const code = document.querySelector<HTMLInputElement>("dialog input:not([type=password])");
    if (!code) throw new Error("no field for the code");
    type(code, "123456");
    await submit();
    expect(sent.at(-1)?.body).toEqual({ password: "correct horse", code: "123456" });
    expect(document.querySelector(".rescue-code")).not.toBeNull();
  });

  it("makes no code before there is a backup, and leads to a job without one", async () => {
    serveInvented({ disks: true }, ({ path }) =>
      path.startsWith("/runs?job_id=6") ? Response.json([]) : undefined,
    );
    await show(<RescuePage id={1} />);
    expect(shown()).toContain(text("rescue.no_backup"));
    expect(button(text("rescue.code.make"))?.disabled).toBe(true);
    clear();
    serveInvented();
    await show(<RescuePage id={1} />);
    expect(shown()).toContain(text("rescue.no_job"));
    expect(button(text("rescue.code.make"))).toBeUndefined();
  });
});

it("says of a stopped disk that it may be half written, and who writes it", async () => {
  serveInvented({ disks: true });
  const snapshot = await diskRun();
  let result: object | null = null;
  serveInvented({ disks: true }, ({ path }) => {
    if (path === "/commands/12") return Response.json({ id: 12, result });
    if (path !== "/restores/12") return undefined;
    return Response.json({
      id: 12,
      snapshot_id: snapshot,
      job_name: "Whole computer",
      snapshot_at: 1_700_000_000,
      device_id: 1,
      device_name: "Office PC",
      ordered_at: 1_700_000_100,
      state: "running",
      kept: 0,
      progress: null,
      rescue: true,
    });
  });
  await show(<RestorePage id={12} />);
  expect(shown()).toContain(text("rescue.running"));
  expect(shown()).toContain(text("restore.by_stick"));
  clear();
  result = { result: "cancelled" };
  await show(<RestorePage id={12} />);
  await settle();
  expect(shown()).toContain(text("disk.partial"));
});
