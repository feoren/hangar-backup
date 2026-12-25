import { afterEach, expect, it, vi } from "vitest";

import serverErrors from "../../server/src/http/error.rs?raw";
import {
  createJob,
  fetchJobs,
  fetchRuns,
  fetchSession,
  NEW_JOB,
  onSignedOut,
  parseErrorCode,
  renameDevice,
  restoreImage,
} from "./api";
import { en } from "./i18n/en";
import { problem, sent, serve } from "./testing";

afterEach(() => {
  onSignedOut(() => undefined);
});

it("takes the server's answer", async () => {
  serve(() =>
    Response.json({ state: "signed_out", server_version: "0.1.0", recovery_key_saved: false }),
  );
  expect(await fetchSession()).toEqual({
    ok: true,
    // An older server says nothing of members.
    value: {
      state: "signed_out",
      serverVersion: "0.1.0",
      recoveryKeySaved: false,
      role: "admin",
      name: null,
      hasMembers: false,
    },
  });
});

it("refuses an answer of another shape", async () => {
  const log = vi.spyOn(console, "error").mockReturnValue();
  for (const body of [null, "x", {}, { state: "other", server_version: "1" }]) {
    serve(() => Response.json(body));
    expect(await fetchSession()).toEqual({ ok: false, error: "other" });
  }
  log.mockRestore();
});

it("tells when the server is gone and when the session is over", async () => {
  const over = vi.fn();
  onSignedOut(over);
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("no network")));
  expect(await fetchSession()).toEqual({ ok: false, error: "unreachable" });
  expect(over).not.toHaveBeenCalled();
  serve(() => problem(401, "signed_out"));
  expect(await renameDevice(1, "x")).toEqual({ ok: false, error: "signed_out" });
  expect(over).toHaveBeenCalledOnce();
});

it("knows its codes and calls every other one `other`", () => {
  expect(parseErrorCode({ code: "wrong_password", message: "" })).toBe("wrong_password");
  for (const value of [null, {}, { code: "page_limits" }]) {
    expect(parseErrorCode(value)).toBe("other");
  }
});

const imageJob = {
  id: 4,
  device_id: 1,
  name: "Disk",
  enabled: true,
  method: "incremental",
  paths: [],
  excludes: [],
  schedules: [],
  retention: { keep_last: 3, keep_days: null },
  image: { source: "/dev/sdb" },
};

it("reads a job with an image, and a job without one has none", async () => {
  const files = { ...imageJob, id: 5, paths: ["/home"], image: undefined };
  serve(() => Response.json([imageJob, files]));
  const answer = await fetchJobs();
  if (!answer.ok) throw new Error("not read");
  expect(answer.value[0]?.image).toEqual({ source: "/dev/sdb" });
  expect(answer.value[1]).not.toHaveProperty("image");
});

it("sends the image of a job only when it has one", async () => {
  serve(() => Response.json(imageJob));
  await createJob(1, { ...NEW_JOB, name: "Disk", image: { source: "/dev/sdb" } });
  await createJob(1, { ...NEW_JOB, name: "Files", paths: ["/home"] });
  expect(sent[0]?.body).toMatchObject({ image: { source: "/dev/sdb" } });
  expect(sent[1]?.body).not.toHaveProperty("image");
});

it("knows the runs that are images", async () => {
  const run = {
    id: 1,
    job_id: 4,
    job_name: "Disk",
    device_id: 1,
    device_name: "d",
    kind: "full",
    state: "succeeded",
    trigger: "schedule",
    started_at: 1,
    finished_at: 2,
    stats: {
      files: 1,
      folders: 0,
      bytes: 9,
      files_read: 1,
      bytes_read: 9,
      bytes_uploaded: 9,
      files_skipped: 0,
    },
    current_path: null,
    message: null,
    restorable: true,
  };
  serve(() =>
    Response.json([
      { ...run, image: true },
      { ...run, id: 2 },
    ]),
  );
  const answer = await fetchRuns({ job: null, before: null });
  if (!answer.ok) throw new Error("not read");
  expect(answer.value.map((one) => one.image === true)).toEqual([true, false]);
});

it("asks for the image of a snapshot to be written to a target of the admin's choice", async () => {
  serve(() => Response.json({ id: 8, result: null }));
  const answer = await restoreImage(3, { deviceId: null, target: "/dev/sdc", overwrite: true });
  expect(answer.ok).toBe(true);
  expect(sent[0]).toEqual({
    path: "/snapshots/3/restore-image",
    method: "POST",
    header: "1",
    body: { device_id: null, target: "/dev/sdc", overwrite: true },
  });
});

it("knows every error it has words for", () => {
  const codes = Object.keys(en)
    // With a second dot it is another wording of the same.
    .filter((key) => /^error\.[a-z_]+$/.test(key))
    .map((key) => key.slice("error.".length))
    .filter((code) => code !== "unreachable");
  expect(codes).toContain("detached");
  for (const code of codes) expect(parseErrorCode({ code })).toBe(code);
});

/** Codes that only an agent or the stick gets, or that no request of this interface leads to: it
 * would show them as `other`. A new code of the server belongs here or in `ERROR_CODES`. */
const NOT_SHOWN = [
  "answer",
  "bad_request",
  "cancelled",
  "chunk",
  "chunks_missing",
  "entry",
  "handed_out",
  "not_included",
  "order",
  "page_conflict",
  "page_limits",
  "pages_missing",
  "request_used",
  "rescue_code",
  "state",
  "token",
  "too_many_runs",
  "version",
];

it("knows every code of the server's errors, or leaves it out on purpose", () => {
  const [errors = ""] = serverErrors.split("#[cfg(test)]");
  const codes = [...errors.matchAll(/StatusCode::[A-Z_]+,\s*"(\w+)"/g)].map(
    ([, code = ""]) => code,
  );
  expect(codes.length).toBeGreaterThan(100);
  const unknown = codes.filter((code) => parseErrorCode({ code }) === "other");
  expect([...new Set(unknown)].sort()).toEqual(NOT_SHOWN);
});
