// A job form that is half filled when the session ends comes back after signing in again.

import { act } from "react";
import { afterEach, beforeEach, expect, it } from "vitest";

import { App } from "./App";
import { draftOf, draftOfJob, readDraft } from "./draft";
import { NEW_JOB } from "./api";
import { clear, click, DEVICE, problem, sent, serve, settle, show, type } from "./testing";
import { text } from "./text";

const JOB = {
  id: 3,
  device_id: 1,
  name: "Documents",
  paths: ["C:/Users/me"],
  excludes: [],
  enabled: true,
  method: "incremental",
  schedules: [],
  retention: { keep_last: 10, keep_days: 90 },
};

let state: string;
/** Who signs in next; `null` is the admin. */
let member: string | null;

beforeEach(() => {
  sessionStorage.clear();
  localStorage.setItem("hangar-backup-seen-version", "9.8.7");
  state = "signed_in";
  member = null;
  serve(({ path }) => {
    const signedIn = state === "signed_in";
    switch (path) {
      case "/session":
        return Response.json({
          state,
          server_version: "9.8.7",
          recovery_key_saved: true,
          role: signedIn ? (member === null ? "admin" : "member") : null,
          name: signedIn ? member : null,
        });
      case "/devices":
        return signedIn ? Response.json([DEVICE]) : problem(401, "signed_out");
      case "/jobs":
        return signedIn ? Response.json([JOB]) : problem(401, "signed_out");
      case "/jobs/3":
        return signedIn ? undefined : problem(401, "signed_out");
      case "/login":
        state = "signed_in";
        return undefined;
      case "/logout":
        state = "signed_out";
        return undefined;
      default:
        return undefined;
    }
  });
});

afterEach(clear);

async function openForm() {
  history.replaceState(null, "", "/jobs/3/edit");
  await show(<App />);
}

const nameField = () => document.querySelector<HTMLInputElement>('input[maxlength="100"]');

function rename(value: string) {
  const field = nameField();
  if (!field) throw new Error("no name field");
  type(field, value);
}

const notice = () => document.querySelector(".notice.draft");

async function signIn() {
  const password = document.querySelector<HTMLInputElement>("input[type=password]");
  if (!password) throw new Error("no sign-in");
  type(password, "correct horse");
  act(() => {
    document.querySelector("form")?.requestSubmit();
  });
  await settle();
}

it("brings back what was typed when the session ended while saving", async () => {
  await openForm();
  expect(notice()).toBeNull();
  rename("Photos");
  state = "signed_out";
  await click(text("save"));
  expect(document.querySelectorAll("input[type=password]").length).toBe(1);
  await signIn();
  expect(location.pathname).toBe("/jobs/3/edit");
  expect(nameField()?.value).toBe("Photos");
  expect(notice()?.textContent).toContain(text("job.draft.restored"));
  await click(text("save"));
  expect(sent.at(-1)).toMatchObject({ path: "/jobs/3", body: { name: "Photos" } });
  expect(readDraft(draftOfJob(3))).toBeNull();
});

it("leaves nothing of it for somebody else who signs in in the same tab", async () => {
  await openForm();
  rename("Photos");
  state = "signed_out";
  await click(text("save"));
  expect(readDraft(draftOfJob(3))?.name).toBe("Photos");
  member = "Mara";
  await signIn();
  // Only what the new session needs.
  expect(Object.keys(sessionStorage)).toEqual(["hangar-backup-session"]);
});

it("leaves nothing for somebody else after the page was loaded again either", async () => {
  await openForm();
  rename("Photos");
  state = "signed_out";
  await click(text("save"));
  clear();
  member = "Mara";
  await openForm();
  expect(readDraft(draftOfJob(3))?.name).toBe("Photos");
  await signIn();
  // Only what the new session needs.
  expect(Object.keys(sessionStorage)).toEqual(["hangar-backup-session"]);
  // The one who typed it finds it, though.
  clear();
  member = null;
  await openForm();
  rename("Videos");
  state = "signed_out";
  await click(text("save"));
  clear();
  await openForm();
  await signIn();
  expect(nameField()?.value).toBe("Videos");
});

it("throws a restored draft away on request and starts from the job as it is", async () => {
  await openForm();
  rename("Photos");
  state = "signed_out";
  await click(text("save"));
  await signIn();
  await click(text("job.draft.discard"));
  expect(notice()).toBeNull();
  expect(nameField()?.value).toBe("Documents");
  expect(readDraft(draftOfJob(3))).toBeNull();
  // The page starts again at its heading, not at the top of the document.
  expect(document.activeElement?.tagName).toBe("H1");
});

it("keeps no draft when the form is left, cancelled or signed out of on purpose", async () => {
  await openForm();
  rename("Photos");
  expect(readDraft(draftOfJob(3))?.name).toBe("Photos");
  await click(text("cancel"));
  expect(readDraft(draftOfJob(3))).toBeNull();

  clear();
  await openForm();
  expect(notice()).toBeNull();
  rename("Photos");
  await click(text("nav.overview"));
  expect(readDraft(draftOfJob(3))).toBeNull();

  clear();
  await openForm();
  rename("Photos");
  await click(text("logout"));
  expect(sessionStorage.length).toBe(0);
});

it("keeps nothing while the form holds just what it started with", async () => {
  await openForm();
  rename("Photos");
  rename("Documents");
  expect(sessionStorage.length).toBe(0);
});

it("reads only a draft of the right shape", () => {
  const good = draftOf(NEW_JOB, "");
  sessionStorage.setItem("hangar-backup-draft-job-3", JSON.stringify(good));
  expect(readDraft(draftOfJob(3))).toEqual(good);
  sessionStorage.setItem("hangar-backup-draft-job-3", JSON.stringify({ ...good, method: "full" }));
  expect(readDraft(draftOfJob(3))).toBeNull();
  sessionStorage.setItem("hangar-backup-draft-job-3", "{");
  expect(readDraft(draftOfJob(3))).toBeNull();
});
