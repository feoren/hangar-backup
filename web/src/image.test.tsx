// Images (ADR 0005): making a job of one, telling its backups apart, and writing one back.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { NEW_JOB } from "./api";
import { draftOf, draftOfNew, keepDrafts, readDraft, releaseDrafts } from "./draft";
import { imageError, imageName, isDevicePath, isImagePath } from "./image";
import { EditJob, NewJob } from "./JobForm";
import { Overview } from "./Overview";
import { RestorePage } from "./RestorePage";
import { History, RunPage } from "./Runs";
import { fullOnly, planOf, withMethod } from "./Schedule";
import { SnapshotPage } from "./SnapshotPage";
import {
  clear,
  click,
  DEVICE,
  EMPTY_OVERVIEW,
  problem,
  RUN,
  sent,
  serve,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";

const ABLE = { ...DEVICE, can_image: true };

const IMAGE_JOB = {
  id: 4,
  device_id: 1,
  name: "Disk",
  paths: [],
  excludes: [],
  enabled: true,
  method: "incremental",
  schedules: [{ kind: "full", weekdays: [6], minute: 720 }],
  retention: { keep_last: 10, keep_days: 90 },
  image: { source: "D:\\VMs\\disk.vhdx" },
};

const IMAGE_RUN = {
  ...RUN,
  id: 8,
  job_id: 4,
  job_name: "Disk",
  state: "succeeded",
  stats: { ...RUN.stats, files: 1, bytes: 4_000_000, bytes_read: 4_000_000, files_skipped: 0 },
  warnings: [],
  image: true,
};

beforeEach(() => {
  history.replaceState(null, "", "/");
  sessionStorage.clear();
});
afterEach(() => {
  releaseDrafts();
  clear();
});

describe("the name of a source or target", () => {
  it("is a whole path of the device's own system", () => {
    for (const good of [
      "D:\\VMs\\disk.vhdx",
      "D:/x",
      "\\\\nas\\share\\x",
      "\\\\.\\PhysicalDrive1",
    ]) {
      expect(isImagePath(good, "windows"), good).toBe(true);
    }
    for (const bad of ["disk.img", "D:", "D:disk.img", "/srv/disk.img", "C:\\a\u0007b", ""]) {
      expect(isImagePath(bad, "windows"), bad).toBe(false);
    }
    expect(isImagePath("/dev/sdb", "linux")).toBe(true);
    expect(isImagePath("/", "linux")).toBe(false);
    expect(isImagePath("D:\\x", "macos")).toBe(false);
    expect(isImagePath(`/${"x".repeat(32 * 1024)}`, "linux")).toBe(false);
  });

  it("tells a device from a file as the agent does", () => {
    for (const device of [
      "\\\\.\\PhysicalDrive0",
      "\\\\.\\C:",
      "\\\\?\\C:",
      "\\\\?\\GLOBALROOT\\Device\\Harddisk0\\Partition1",
      "//./C:",
      "/dev/sda",
      "//dev//sda",
      "/dev/./sda",
      "/dev/disk/by-id/x",
    ]) {
      expect(isDevicePath(device), device).toBe(true);
    }
    for (const file of [
      "\\\\?\\C:\\images\\disk.img",
      "\\\\?\\UNC\\nas\\share\\disk.img",
      "C:\\dev\\disk.img",
      "/dev",
      "/home/dev/disk.img",
      "/srv/disk.img",
    ]) {
      expect(isDevicePath(file), file).toBe(false);
    }
  });

  it("gives a job its last name", () => {
    expect(imageName("D:\\VMs\\disk.vhdx")).toBe("disk.vhdx");
    expect(imageName("\\\\.\\PhysicalDrive1")).toBe("PhysicalDrive1");
    expect(imageName("/dev/sdb/")).toBe("sdb");
    expect(imageName("")).toBe("");
  });

  it("says what an error means for an image", () => {
    expect(imageError("unsupported")).toBe("image.error.unsupported");
    expect(imageError("target")).toBe("image.error.target");
    expect(imageError("in_use")).toBe("error.in_use");
  });
});

describe("the times of an image", () => {
  const minute = 600;
  const daily = [
    { kind: "incremental" as const, weekdays: [0, 1, 2, 3, 4, 5], minute },
    { kind: "full" as const, weekdays: [6], minute },
  ];

  it("keep only the full ones, or become weekly", () => {
    expect(fullOnly(daily)).toEqual([{ kind: "full", weekdays: [6], minute }]);
    expect(fullOnly([{ kind: "incremental", weekdays: [1], minute }])).toEqual([
      { kind: "full", weekdays: [6], minute },
    ]);
    expect(fullOnly([])).toEqual([]);
    expect(withMethod([{ kind: "full", weekdays: [6], minute }], "differential")).toEqual([
      { kind: "differential", weekdays: [0, 1, 2, 3, 4, 5], minute },
      { kind: "full", weekdays: [6], minute },
    ]);
    expect(withMethod([], "incremental")).toEqual([]);
  });

  it("know a full one every day as daily", () => {
    const everyDay = [{ kind: "full" as const, weekdays: [0, 1, 2, 3, 4, 5, 6], minute }];
    expect(planOf(everyDay, "incremental", true)).toBe("daily");
    expect(planOf(everyDay, "incremental")).toBe("custom");
    expect(planOf(daily, "incremental", true)).toBe("custom");
  });
});

const sourceField = () => document.querySelector<HTMLInputElement>(".step input:not([type])");
const nameField = () => document.querySelector<HTMLInputElement>('input[maxlength="100"]');

function serveNew(devices: unknown[], answer?: Response) {
  serve(({ path }) => {
    if (path === "/devices") return Response.json(devices);
    if (path === "/devices/1/jobs") return answer ?? Response.json(IMAGE_JOB);
    return undefined;
  });
}

describe("a new job", () => {
  it("offers an image only where the computer can read one", async () => {
    serveNew([DEVICE]);
    await show(<NewJob deviceId={1} />);
    expect(shown()).not.toContain(text("job.content.image.hint"));
    clear();
    serveNew([ABLE]);
    await show(<NewJob deviceId={1} />);
    expect(shown()).toContain(text("job.content.image.hint"));
  });

  it("makes an image of a typed path, with full backups only", async () => {
    serveNew([ABLE]);
    await show(<NewJob deviceId={1} />);
    await click(text("image"));
    expect(shown()).not.toContain(text("job.paths.choose"));
    expect(shown()).not.toContain(text("job.excludes"));
    expect(shown()).not.toContain(text("method"));
    expect(shown()).toContain(text("plan.daily.full.hint"));
    expect(shown()).toContain(text("job.missing.source"));
    const field = sourceField();
    if (!field) throw new Error("no source field");
    // A relative path would lead wherever the agent runs: said once something is typed.
    type(field, "disk.vhdx");
    expect(shown()).toContain(text("image.path.wrong"));
    expect(field.getAttribute("aria-invalid")).toBe("true");
    type(field, " D:\\VMs\\disk.vhdx ");
    expect(shown()).not.toContain(text("image.path.wrong"));
    // The name follows the source until one of its own is typed.
    expect(nameField()?.value).toBe("disk.vhdx");
    await click(text("job.create"));
    expect(sent.at(-1)).toMatchObject({
      path: "/devices/1/jobs",
      body: {
        name: "disk.vhdx",
        paths: [],
        excludes: [],
        schedules: [{ kind: "full", weekdays: [6], minute: 720 }],
        image: { source: "D:\\VMs\\disk.vhdx" },
      },
    });
    expect(location.pathname).toBe("/jobs/4");
  });

  it("makes every day a full image and goes back to files with the plan of files", async () => {
    serveNew([ABLE]);
    await show(<NewJob deviceId={1} />);
    await click(text("image"));
    const field = sourceField();
    if (!field) throw new Error("no source field");
    // Reading a whole drive has not been tested on a real one: not offered.
    type(field, "\\\\.\\PhysicalDrive1");
    expect(shown()).toContain(text("job.source.drive"));
    expect(shown()).toContain(text("job.missing.source"));
    type(field, "D:\\disk.img");
    expect(shown()).not.toContain(text("job.source.drive"));
    await click(text("plan.daily"));
    await click(text("job.create"));
    expect(sent.at(-1)?.body).toMatchObject({
      schedules: [{ kind: "full", weekdays: [0, 1, 2, 3, 4, 5, 6], minute: 720 }],
    });
    await click(text("job.content.files"));
    expect(shown()).toContain(text("job.paths.choose"));
    expect(shown()).toContain(text("plan.daily.hint"));
  });

  it("says when the computer cannot make images", async () => {
    serveNew([ABLE], problem(409, "unsupported"));
    await show(<NewJob deviceId={1} />);
    await click(text("image"));
    const field = sourceField();
    if (field) type(field, "D:\\disk.img");
    await click(text("job.create"));
    expect(shown()).toContain(text("image.error.unsupported"));
    expect(shown()).not.toContain(text("error.unsupported"));
  });

  it("keeps a half typed image when the session ends", async () => {
    serveNew([ABLE]);
    await show(<NewJob deviceId={1} />);
    await click(text("image"));
    const field = sourceField();
    if (field) type(field, "D:\\VMs");
    expect(readDraft(draftOfNew(1))?.image).toBe("D:\\VMs");
    keepDrafts();
    clear();
    serveNew([ABLE]);
    await show(<NewJob deviceId={1} />);
    expect(shown()).toContain(text("job.draft.restored"));
    expect(sourceField()?.value).toBe("D:\\VMs");
  });
});

describe("a draft", () => {
  it("of before images is one of files", () => {
    const old: Record<string, unknown> = { ...draftOf(NEW_JOB, "") };
    Reflect.deleteProperty(old, "image");
    sessionStorage.setItem("hangar-backup-draft-new-1", JSON.stringify(old));
    expect(readDraft(draftOfNew(1))?.image).toBeNull();
  });

  it("of a job that exists keeps what the job backs up", async () => {
    const draft = { ...draftOf(NEW_JOB, null), name: "Other" };
    sessionStorage.setItem("hangar-backup-draft-job-4", JSON.stringify(draft));
    serve(({ path }) => {
      if (path === "/devices") return Response.json([ABLE]);
      return path === "/jobs" ? Response.json([IMAGE_JOB]) : undefined;
    });
    await show(<EditJob id={4} />);
    expect(nameField()?.value).toBe("Other");
    expect(sourceField()?.value).toBe("D:\\VMs\\disk.vhdx");
    await click(text("save"));
    expect(sent.at(-1)?.body).toMatchObject({
      paths: [],
      schedules: [{ kind: "full", weekdays: [6], minute: 720 }],
      image: { source: "D:\\VMs\\disk.vhdx" },
    });
  });
});

it("changes an image job without offering files, kinds or exclusions", async () => {
  serve(({ path }) => {
    if (path === "/devices") return Response.json([ABLE]);
    return path === "/jobs" ? Response.json([IMAGE_JOB]) : undefined;
  });
  await show(<EditJob id={4} />);
  expect(shown()).not.toContain(text("job.content.files"));
  expect(shown()).not.toContain(text("job.excludes"));
  expect(shown()).not.toContain(text("method"));
  const field = nameField();
  if (field) type(field, "Whole disk");
  await click(text("save"));
  expect(sent.at(-1)).toMatchObject({
    path: "/jobs/4",
    body: { name: "Whole disk", paths: [], image: { source: "D:\\VMs\\disk.vhdx" } },
  });
});

it("names the source of an image job and always starts a full one", async () => {
  serve(({ path }) => {
    if (path === "/devices") return Response.json([ABLE]);
    if (path === "/jobs") return Response.json([IMAGE_JOB]);
    if (path === "/overview") return Response.json({ ...EMPTY_OVERVIEW, latest: [IMAGE_RUN] });
    return path === "/jobs/4/run" ? Response.json({ id: 9, result: null }) : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("image.of", { source: "D:\\VMs\\disk.vhdx" }));
  expect(shown()).toContain(text("restore"));
  expect(shown()).not.toContain(text("job.files"));
  expect(document.querySelector(".more-menu")).toBeNull();
  await click(text("run.start"));
  expect(sent.at(-1)).toMatchObject({ path: "/jobs/4/run", body: { kind: "full" } });
});

it("shows how much of an image was read while it runs", async () => {
  const running = {
    ...IMAGE_RUN,
    state: "running",
    finished_at: null,
    stats: { ...IMAGE_RUN.stats, bytes_read: 1_000_000 },
  };
  serve(({ path }) => {
    if (path === "/devices") return Response.json([ABLE]);
    if (path === "/jobs") return Response.json([IMAGE_JOB]);
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, running: [running] })
      : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("progress.image", { read: "1 MB", size: "4 MB" }));
});

it("tells an image apart in the history and on its run", async () => {
  serve(({ path }) => {
    if (path === "/devices") return Response.json([ABLE]);
    if (path.startsWith("/runs?")) return Response.json([IMAGE_RUN]);
    return path === "/runs/8" ? Response.json(IMAGE_RUN) : undefined;
  });
  await show(<History />);
  expect(shown()).toContain(`Laptop, ${text("image")}`);
  expect(document.querySelector('a[href="/backups/8"]')?.textContent).toBe(text("restore"));
  clear();
  serve(({ path }) => {
    if (path === "/devices") return Response.json([ABLE]);
    return path === "/runs/8" ? Response.json(IMAGE_RUN) : undefined;
  });
  await show(<RunPage id={8} />);
  expect(shown()).toContain(text("image"));
  expect(shown()).not.toContain(text("stats.files"));
  expect(shown()).not.toContain(text("stats.skipped"));
});

describe("a backup of an image", () => {
  const backup =
    (devices: unknown[], answer?: Response) =>
    ({ path }: { path: string }): Response | undefined => {
      if (path === "/runs/8") return Response.json(IMAGE_RUN);
      if (path.startsWith("/runs?")) return Response.json([IMAGE_RUN]);
      if (path === "/devices") return Response.json(devices);
      if (path === "/jobs") return Response.json([IMAGE_JOB]);
      if (path.startsWith("/snapshots/8/entries")) return problem(409, "image");
      return path === "/snapshots/8/restore-image"
        ? (answer ?? Response.json({ id: 12, result: null }))
        : undefined;
    };
  const target = () => document.querySelector<HTMLInputElement>("dialog input:not([type])");
  const submit = () => document.querySelector<HTMLButtonElement>("dialog [type=submit]");

  it("offers no files, search or download, only writing it back", async () => {
    serve(backup([ABLE]));
    await show(<SnapshotPage id={8} path={null} />);
    expect(shown()).toContain(text("image.backup", { size: "4 MB" }));
    expect(document.querySelector("input[type=search]")).toBeNull();
    expect(document.querySelector("a[download]")).toBeNull();
    expect(shown()).not.toContain(text("restore.all"));
    expect(document.querySelector("[role=alert]")).toBeNull();
  });

  it("writes it into a file the admin names, without overwriting unless asked", async () => {
    serve(backup([ABLE]));
    await show(<SnapshotPage id={8} path={null} />);
    await click(text("image.restore"));
    expect(submit()?.disabled).toBe(true);
    expect(shown()).toContain(text("image.plan.pick"));
    const field = target();
    if (!field) throw new Error("no target");
    // A whole disk has its own way back, with its own questions.
    type(field, "\\\\.\\PhysicalDrive1");
    expect(shown()).toContain(text("image.target.drive"));
    expect(submit()?.disabled).toBe(true);
    type(field, "restored.img");
    expect(shown()).toContain(text("image.path.wrong"));
    type(field, "E:\\restored.img");
    expect(submit()?.disabled).toBe(false);
    const said = { target: "E:\\restored.img", device: "Laptop", size: "4 MB" };
    expect(shown()).toContain(text("image.plan.keep", said));
    expect(shown()).not.toContain(text("image.overwrite.lost"));
    await click(text("image.overwrite"));
    expect(shown()).toContain(text("image.plan.overwrite", said));
    expect(shown()).toContain(text("image.overwrite.lost"));
    expect(submit()?.className).toBe("danger");
    await click(text("image.submit.overwrite"));
    expect(sent.at(-1)).toEqual({
      path: "/snapshots/8/restore-image",
      method: "POST",
      header: "1",
      body: { device_id: 1, target: "E:\\restored.img", overwrite: true },
    });
    expect(location.pathname).toBe("/restores/12");
  });

  it("says why the server refused", async () => {
    const codes = ["in_use", "unsupported", "target", "not_image", "image"] as const;
    for (const code of codes) {
      serve(backup([ABLE], problem(code === "target" ? 422 : 409, code)));
      await show(<SnapshotPage id={8} path={null} />);
      await click(text("image.restore"));
      const field = target();
      if (field) type(field, "E:\\restored.img");
      act(() => {
        submit()?.click();
      });
      await settle();
      expect(document.querySelector("dialog [role=alert]")?.textContent).toBe(
        text(imageError(code)),
      );
      clear();
    }
  });

  it("offers another computer only when its program can write images", async () => {
    const server = { ...DEVICE, id: 2, name: "Server", platform: "linux" };
    const older = { ...DEVICE, id: 3, name: "Old" };
    serve(backup([DEVICE, { ...server, can_image: true }, older]));
    await show(<SnapshotPage id={8} path={null} />);
    await click(text("image.restore"));
    const options = [...document.querySelectorAll("dialog option")].map((o) => o.textContent);
    expect(options).toEqual(["Laptop", "Server"]);
  });
});

it("counts no files while an image is written back, and says that a cancelled one changed nothing", async () => {
  const entry = {
    id: 12,
    snapshot_id: 8,
    job_name: "Disk",
    snapshot_at: 1_700_000_000,
    device_id: 1,
    device_name: "Laptop",
    ordered_at: 1_700_000_100,
    state: "running",
    kept: 0,
    progress: { files: 0, kept: 0, failed: 0, bytes: 2_000_000, total_files: null },
  };
  let result: object | null = null;
  serve(({ path }) => {
    if (path === "/restores/12") return Response.json(entry);
    if (path === "/runs/8") return Response.json(IMAGE_RUN);
    return path === "/commands/12" ? Response.json({ id: 12, result }) : undefined;
  });
  await show(<RestorePage id={12} />);
  expect(shown()).toContain(text("image.progress", { size: "2 MB" }));
  expect(shown()).not.toContain(text("restore.progress.count", { done: "0", size: "2 MB" }));
  clear();
  result = { result: "cancelled" };
  await show(<RestorePage id={12} />);
  expect(shown()).toContain(text("image.cancelled"));
  expect(shown()).not.toContain(text("restore.cancelled.hint"));
});

it("says that an image is back and checked, with its size and no file counts", async () => {
  const entry = {
    id: 12,
    snapshot_id: 8,
    job_name: "Disk",
    snapshot_at: 1_700_000_000,
    device_id: 1,
    device_name: "Laptop",
    ordered_at: 1_700_000_100,
    state: "succeeded",
    kept: 0,
  };
  const result = {
    result: "restored",
    files: 1,
    bytes: 4_000_000,
    kept: 0,
    failed: 0,
    warnings: [],
  };
  serve(({ path }) => {
    if (path === "/restores/12") return Response.json(entry);
    if (path === "/runs/8") return Response.json(IMAGE_RUN);
    return path === "/commands/12" ? Response.json({ id: 12, result }) : undefined;
  });
  await show(<RestorePage id={12} />);
  expect(shown()).toContain(text("image.restored"));
  expect(shown()).toContain("4 MB");
  expect(shown()).not.toContain(text("restore.files"));
  expect(shown()).not.toContain(text("restore.kept"));
});
