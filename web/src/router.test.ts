import { afterEach, expect, it } from "vitest";

import {
  navigate,
  parseRoute,
  setWay,
  settingsAddress,
  snapshotAddress,
  transferAddress,
  versionsAddress,
} from "./router";

const usual = {
  read: () => location.pathname + location.search,
  show: (address: string) => address,
};
afterEach(() => {
  setWay(usual);
  history.replaceState(null, "", "/");
});

it("keeps a path whole on its way through an address", () => {
  const path = "D:/Office & more/50% #1/Übersicht.xlsx";
  expect(parseRoute(versionsAddress(4, path))).toEqual({ page: "versions", id: 4, path });
  expect(parseRoute(snapshotAddress(7, path))).toMatchObject({ id: 7, path });
  expect(parseRoute("/statistics")).toEqual({ page: "statistics" });
});

it("finds no versions without a file or a computer", () => {
  expect(parseRoute("/devices/4/versions").page).not.toBe("versions");
  expect(parseRoute("/devices/x/versions?path=a").page).not.toBe("versions");
});

it("stays below another address when told to", () => {
  setWay({ read: () => location.hash.slice(1) || "/", show: (address) => `#${address}` });
  navigate("/statistics");
  expect(location.hash).toBe("#/statistics");
  expect(location.pathname).toBe("/");
});

it("knows the parts of the settings, and the first one without a name", () => {
  expect(parseRoute("/settings")).toEqual({ page: "settings", tab: null, card: null });
  expect(parseRoute(settingsAddress("people"))).toMatchObject({ tab: "people", card: null });
  expect(parseRoute(settingsAddress("safe", "copy"))).toMatchObject({ tab: "safe", card: "copy" });
  expect(parseRoute("/settings/other").page).toBe("missing");
  expect(parseRoute("/emergency")).toEqual({ page: "emergency" });
  expect(parseRoute(transferAddress(3))).toEqual({ page: "transfer", id: 3 });
  expect(parseRoute("/jobs/x/transfer").page).toBe("missing");
});
