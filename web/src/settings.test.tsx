// The settings in parts: each with its address, a search across all of them, and the way to a card.

import { act } from "react";
import { afterEach, beforeEach, expect, it } from "vitest";

import { App } from "./App";
import { navigate } from "./router";
import { clear, click, serveInvented, settle, show, shown, type } from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/settings");
  localStorage.clear();
});
afterEach(clear);

const tabs = () => [...document.querySelectorAll<HTMLAnchorElement>(".page-tabs a")];
const current = () => document.querySelector(".page-tabs [aria-current]")?.textContent;
const found = () =>
  [...document.querySelectorAll(".settings-found strong")].map((one) => one.textContent);
const field = () => {
  const input = document.querySelector<HTMLInputElement>(".settings-bar input");
  if (!input) throw new Error("no search");
  return input;
};
const go = async (address: string) => {
  act(() => {
    navigate(address);
  });
  await settle();
};

it("shows one part at a time, each at its own address", async () => {
  serveInvented({ members: true });
  await show(<App />);
  expect(tabs().map((one) => one.getAttribute("href"))).toEqual([
    "/settings/told",
    "/settings/safe",
    "/settings/people",
    "/settings/access",
  ]);
  expect(current()).toBe(text("settings.told"));
  expect(shown()).toContain(text("notices.text"));
  expect(shown()).not.toContain(text("copy2.text"));
  await click(text("settings.safe"));
  expect(location.pathname).toBe("/settings/safe");
  expect(current()).toBe(text("settings.safe"));
  expect(shown()).toContain(text("copy2.text"));
  expect(shown()).not.toContain(text("notices.text"));
});

it("finds a card on any part, without accents or case, and goes there", async () => {
  serveInvented({ members: true });
  await show(<App />);
  type(field(), text("password.label").toUpperCase());
  expect(found()[0]).toBe(text("password.label"));
  type(field(), text("copy2"));
  expect(found()).toEqual([text("copy2")]);
  // What was typed on the card behind it is still there.
  expect(document.querySelector("[hidden] .settings-group")).not.toBeNull();
  await click(text("copy2"));
  expect(location.pathname + location.search).toBe("/settings/safe?card=copy");
  expect(field().value).toBe("");
  expect(document.activeElement?.getAttribute("aria-label")).toBe(text("copy2"));
});

it("goes to the first one with Enter, and to the same one twice", async () => {
  serveInvented({ members: true });
  await show(<App />);
  for (let time = 0; time < 2; time += 1) {
    type(field(), text("lock"));
    act(() => {
      field().focus();
      field().form?.requestSubmit();
    });
    await settle();
    expect(location.search).toBe("?card=lock-period");
    expect(document.activeElement?.getAttribute("aria-label")).toBe(text("lock"));
  }
});

it("says when nothing was found, and shows the part again with Escape", async () => {
  serveInvented({ members: true });
  await show(<App />);
  type(field(), "xyzzy");
  expect(document.querySelector(".settings-bar [role=status]")?.textContent).toBe(
    text("settings.search.none"),
  );
  act(() => {
    field().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(field().value).toBe("");
  expect(document.querySelector("[hidden] .settings-group")).toBeNull();
});

it("leads old links to the part they mean", async () => {
  serveInvented({ members: true });
  await show(<App />);
  await go("/activity");
  await click(text("nav.settings"));
  expect(current()).toBe(text("settings.told"));
  await go("/settings/nowhere");
  expect(shown()).toContain(text("error.not_found"));
});
