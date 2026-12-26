// The page of a computer in its parts, and the way back up above every title.

import { afterEach, describe, expect, it } from "vitest";

import { DevicePage, DeviceSettingsPage } from "./DevicePage";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { FindPage } from "./FindPage";
import { deviceSettingsAddress, parseRoute } from "./router";
import { rightsOf, RightsContext } from "./rights";
import { JobPage } from "./Runs";
import { clear, serveInvented, show, shown } from "./testing";
import { text } from "./text";

afterEach(clear);

const links = (place: string) =>
  [...document.querySelectorAll(`${place} a`)].map((one) => one.getAttribute("href"));

describe("the parts of a computer", () => {
  it("stand at addresses of their own, and say which one is shown", async () => {
    serveInvented();
    const parts = ["/devices/1", "/devices/1/search", "/devices/1/settings"];
    for (const [at, page] of [
      <DevicePage id={1} />,
      <DeviceSearchPage id={1} query="" />,
      <DeviceSettingsPage id={1} />,
    ].entries()) {
      await show(page);
      expect(links(".page-tabs")).toEqual(parts);
      const current = document.querySelector(".page-tabs [aria-current]");
      expect(current?.getAttribute("href")).toBe(parts[at]);
      clear();
    }
    expect(parseRoute(deviceSettingsAddress(4))).toEqual({ page: "device_settings", id: 4 });
  });

  it("offer a member what a member may do", async () => {
    serveInvented();
    await show(
      <RightsContext value={rightsOf("member")}>
        <DeviceSettingsPage id={1} />
      </RightsContext>,
    );
    expect(document.querySelector(".page-tabs [aria-current]")?.textContent).toBe(
      text("device.about"),
    );
    expect(document.querySelector(".facts")).not.toBeNull();
    expect(document.querySelector("main button, .card button")).toBeNull();
    expect(shown()).not.toContain(text("device.leave"));
  });
});

describe("the newest backups", () => {
  it("lead into the files of each job, of one computer or of all of them", async () => {
    serveInvented();
    await show(<DeviceSearchPage id={1} query="" />);
    const own = links(".newest");
    expect(own.length).toBeGreaterThan(0);
    expect(own.every((address) => /^\/backups\/\d+$/.test(address ?? ""))).toBe(true);
    expect(document.querySelector(".newest h3")).toBeNull();
    clear();
    await show(<FindPage query="" />);
    expect(links(".newest").length).toBeGreaterThan(own.length);
    expect(document.querySelectorAll(".newest h3").length).toBeGreaterThan(1);
  });

  it("make room for what a search found", async () => {
    serveInvented();
    await show(<FindPage query="report" />);
    expect(document.querySelector(".newest")).toBeNull();
  });
});

it("shows above the title where a page belongs", async () => {
  serveInvented();
  await show(<JobPage id={1} />);
  const trail = document.querySelector(".trail");
  expect(trail?.getAttribute("aria-label")).toBe(text("trail"));
  expect(links(".trail")).toEqual(["/", "/devices/1"]);
  // In a tab of the browser the name of a job alone would not say of which computer it is.
  expect(document.title).toContain(trail?.querySelector("li:last-child")?.textContent ?? "?");
});
