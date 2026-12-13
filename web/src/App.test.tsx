import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { App } from "./App";
import { text } from "./text";

let root: Root;
let state: string;
let answers: Record<string, { status: number; code?: string }>;
const sent: { path: string; header: string | null; body: unknown }[] = [];

vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);

beforeEach(async () => {
  sent.length = 0;
  answers = {};
  vi.stubGlobal("fetch", (path: string, init?: RequestInit) => {
    if (path === "/api/v1/session") {
      return Promise.resolve(Response.json({ state, server_version: "9.8.7" }));
    }
    const body: unknown = typeof init?.body === "string" ? JSON.parse(init.body) : null;
    sent.push({ path, header: new Headers(init?.headers).get("x-hangar-backup"), body });
    const { status, code } = answers[path] ?? { status: 204 };
    if (status === 204) state = path === "/api/v1/logout" ? "signed_out" : "signed_in";
    return Promise.resolve(
      status === 204 ? new Response(null, { status }) : Response.json({ code }, { status }),
    );
  });
  await Promise.resolve();
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  document.body.innerHTML = "";
});

async function open(initial: string) {
  state = initial;
  const container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  await act(async () => {
    root.render(<App />);
    await Promise.resolve();
  });
  await settle();
}

const settle = () =>
  act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });

async function fill(values: string[]) {
  const inputs = document.querySelectorAll("input");
  expect(inputs.length).toBe(values.length);
  inputs.forEach((input, index) => {
    act(() => {
      // Past React's own setter, which would hide the change from it.
      Reflect.set(HTMLInputElement.prototype, "value", values[index], input);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  });
  act(() => {
    document.querySelector("form")?.requestSubmit();
  });
  await settle();
}

const shown = () => document.body.textContent;

it("signs in and out", async () => {
  await open("signed_out");
  await fill(["correct horse"]);
  expect(sent).toEqual([
    { path: "/api/v1/login", header: "1", body: { password: "correct horse" } },
  ]);
  expect(shown()).toContain("9.8.7");
  act(() => {
    document.querySelector("button")?.click();
  });
  await settle();
  expect(sent[1]?.path).toBe("/api/v1/logout");
  expect(document.querySelectorAll("input").length).toBe(1);
});

it("says what is wrong and lets try again", async () => {
  await open("signed_out");
  answers["/api/v1/login"] = { status: 403, code: "wrong_password" };
  await fill(["wrong"]);
  expect(document.querySelector("[role=alert]")?.textContent).toBe(text("error.wrong_password"));
  delete answers["/api/v1/login"];
  await fill(["right"]);
  expect(shown()).toContain(text("home.text"));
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
  expect(shown()).toContain(text("home.text"));
});

it("goes to the sign-in when somebody else set the server up", async () => {
  await open("setup");
  answers["/api/v1/setup"] = { status: 409, code: "already_set_up" };
  state = "signed_out";
  await fill(["CODE", "long enough", "long enough"]);
  expect(document.querySelectorAll("input").length).toBe(1);
});
