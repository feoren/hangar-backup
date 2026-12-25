import { act } from "react";
import { afterEach, beforeEach, expect, it } from "vitest";

import { App } from "./App";
import { CHANGELOG } from "./changelog";
import {
  clear,
  click,
  EMPTY_OVERVIEW,
  problem,
  sent,
  serve,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";

let state: string;
let refusal: Response | undefined;
let keySaved: boolean;

beforeEach(() => {
  localStorage.clear();
  document.documentElement.dataset["theme"] = "dark";
  refusal = undefined;
  keySaved = true;
  history.replaceState(null, "", "/");
  serve(({ path }) => {
    switch (path) {
      case "/session":
        return Response.json({ state, server_version: "9.8.7", recovery_key_saved: keySaved });
      case "/devices":
      case "/jobs":
        return state === "signed_in" ? Response.json([]) : problem(401, "signed_out");
      case "/overview":
        return state === "signed_in" ? Response.json(EMPTY_OVERVIEW) : problem(401, "signed_out");
      case "/statistics":
        return Response.json([]);
      case "/setup":
      case "/login":
      case "/logout":
        if (refusal) return refusal;
        state = path === "/logout" ? "signed_out" : "signed_in";
        return undefined;
      default:
        return undefined;
    }
  });
});

afterEach(clear);

async function open(initial: string) {
  state = initial;
  await show(<App />);
}

async function fill(values: string[]) {
  const inputs = document.querySelectorAll("input");
  expect(inputs.length).toBe(values.length);
  inputs.forEach((input, index) => {
    type(input, values[index] ?? "");
  });
  act(() => {
    document.querySelector("form")?.requestSubmit();
  });
  await settle();
}

it("signs in and out", async () => {
  await open("signed_out");
  await fill(["correct horse"]);
  expect(sent).toEqual([
    { method: "POST", path: "/login", header: "1", body: { password: "correct horse" } },
  ]);
  expect(shown()).toContain(text("overview.empty"));
  // A screen reader goes on with the new page.
  expect(document.activeElement?.textContent).toBe(text("nav.overview"));
  await click(text("logout"));
  expect(sent[1]?.path).toBe("/logout");
  expect(document.querySelectorAll("input").length).toBe(1);
});

it("says what is wrong and lets try again", async () => {
  await open("signed_out");
  refusal = problem(403, "wrong_password");
  await fill(["wrong"]);
  expect(document.querySelector("[role=alert]")?.textContent).toBe(text("error.wrong_password"));
  refusal = undefined;
  await fill(["right"]);
  expect(shown()).toContain(text("overview.empty"));
});

it("checks a new password before sending it", async () => {
  await open("setup");
  await fill(["CODE", "short", "short"]);
  expect(document.querySelector("[role=alert]")?.textContent).toBe(text("password.short"));
  const wrong = document.querySelector("[aria-invalid=true]");
  expect(wrong?.id).toBe("password");
  expect(document.activeElement).toBe(wrong);
  expect(wrong?.getAttribute("aria-describedby")).toContain("form-error");
  await fill(["CODE", "long enough", "something else"]);
  expect(document.querySelector("[role=alert]")?.textContent).toBe(text("password.differs"));
  expect(sent).toEqual([]);
  await fill(["CODE", "long enough", "long enough"]);
  expect(sent[0]?.body).toEqual({ setup_code: "CODE", password: "long enough" });
  expect(shown()).toContain(text("overview.empty"));
});

it("goes to the sign-in when somebody else set the server up", async () => {
  await open("setup");
  refusal = problem(409, "already_set_up");
  state = "signed_out";
  await fill(["CODE", "long enough", "long enough"]);
  expect(document.querySelectorAll("input").length).toBe(1);
});

it("goes to the sign-in once the session is over", async () => {
  await open("signed_in");
  state = "signed_out";
  await click(text("nav.runs"));
  await click(text("nav.overview"));
  expect(document.querySelectorAll("input[type=password]").length).toBe(1);
});

it("reminds of the recovery key until it is saved", async () => {
  keySaved = false;
  await open("signed_in");
  expect(shown()).toContain(text("key.unsaved"));
  await click(text("key.show"));
  expect(location.pathname).toBe("/settings/safe");
});

it("switches between dark and light and folds the menu, and remembers both", async () => {
  await open("signed_in");
  const root = document.documentElement;
  const theme = () => document.querySelector<HTMLButtonElement>("[role=switch]");
  expect(theme()?.getAttribute("aria-checked")).toBe("true");
  act(() => theme()?.click());
  expect(root.dataset["theme"]).toBe("light");
  expect(theme()?.getAttribute("aria-checked")).toBe("false");
  act(() => document.querySelector<HTMLButtonElement>(".fold")?.click());
  expect(document.querySelector("[data-folded]")).not.toBeNull();
  clear();
  await open("signed_in");
  expect(theme()?.getAttribute("aria-checked")).toBe("false");
  expect(document.querySelector("[data-folded]")).not.toBeNull();
});

it("shows what is new on request, and by itself only after an update", async () => {
  await open("signed_in");
  expect(document.querySelector(".news")).toBeNull();
  await click(text("whatsnew"));
  const entries = () => [...document.querySelectorAll<HTMLDetailsElement>(".news details")];
  expect(entries().map((entry) => entry.open)).toEqual(CHANGELOG.map((_, index) => index === 0));
  clear();
  await open("signed_in");
  expect(document.querySelector(".news")).toBeNull();
  clear();
  localStorage.setItem("hangar-backup-seen-version", "0.0.1");
  await open("signed_in");
  expect(document.querySelector(".news")).not.toBeNull();
});

it("asks for the code of the second step only when the server wants one", async () => {
  await open("signed_out");
  refusal = problem(401, "code_needed");
  await fill(["correct horse"]);
  expect(shown()).toContain(text("factor.code.hint"));
  // It is a question, not an error.
  expect(document.querySelector("[role=alert]")?.textContent ?? "").toBe("");
  refusal = problem(401, "code");
  await fill(["123 456"]);
  expect(sent.at(-1)?.body).toEqual({ password: "correct horse", code: "123456" });
  expect(document.querySelector("[role=alert]")?.textContent).toBe(text("error.code"));
  // Back to the password, in case it was the wrong one.
  await click(text("back"));
  refusal = undefined;
  await fill(["another one"]);
  expect(sent.at(-1)?.body).toEqual({ password: "another one" });
  expect(shown()).toContain(text("overview.empty"));
});
