import { beforeAll, describe, expect, it } from "vitest";

import { fetchDevices, PLAIN_LOOK, type Device, type DeviceLook } from "./api";
import {
  groupNames,
  groupsOf,
  groupTyped,
  isGrouped,
  moved,
  positionIn,
  positions,
  swapped,
} from "./look";
import { DEVICE, serve } from "./testing";

let plain: Device;
beforeAll(async () => {
  serve(() => Response.json([DEVICE]));
  const answer = await fetchDevices();
  if (!answer.ok || !answer.value[0]) throw new Error("no computer");
  [plain] = answer.value;
  // An older server says nothing about it.
  expect(plain.look).toEqual(PLAIN_LOOK);
});

const device = (id: number, look: Partial<DeviceLook> = {}): Device => ({
  ...plain,
  id,
  look: { ...PLAIN_LOOK, ...look },
});
const ids = (devices: Device[]) =>
  groupsOf(devices).map(({ name, devices: inside }) => [name, inside.map(({ id }) => id)]);

describe("the groups of the computers", () => {
  it("leave everything as the server has it while there are none", () => {
    const devices = [device(3), device(1), device(2)];
    expect(isGrouped(devices)).toBe(false);
    expect(ids(devices)).toEqual([[null, [3, 1, 2]]]);
  });

  it("stand where their first computer does", () => {
    const devices = [
      device(1, { group: "Home", position: -1 }),
      device(2, { group: "Work", position: -3 }),
      device(3, { group: "Home", position: -4 }),
      device(4, { position: -2 }),
    ];
    expect(ids(devices)).toEqual([
      ["Home", [3, 1]],
      ["Work", [2]],
      [null, [4]],
    ]);
  });

  it("go by their names where nobody ordered them, those without one at the end", () => {
    const devices = [device(1), device(2, { group: "Work" }), device(3, { group: "Home" })];
    expect(ids(devices)).toEqual([
      ["Home", [3]],
      ["Work", [2]],
      [null, [1]],
    ]);
    expect(groupNames(devices)).toEqual(["Home", "Work"]);
  });

  it("are stored so the same order comes out, and a new computer comes last", () => {
    const devices = [device(1, { group: "Work" }), device(2, { group: "Home" }), device(3)];
    const wanted = moved(groupsOf(devices), 0, 1);
    const stored = positions(wanted);
    const after = devices.map((one) => stored.find(({ id }) => id === one.id) ?? one);
    const together = devices.map((one, at) => ({ ...one, look: after[at]?.look ?? one.look }));
    expect(groupsOf(together).map(({ name }) => name)).toEqual(["Work", "Home", null]);
    expect(ids([...together, device(4)]).at(-1)).toEqual([null, [3, 4]]);
    // Only what is not so yet.
    expect(positions(groupsOf(together))).toEqual([]);
  });

  it("take somebody new at their end and stay where they are", () => {
    const devices = [
      device(1, { group: "Work", position: -3 }),
      device(2, { group: "Work", position: -2 }),
      device(3, { group: "Home", position: -1 }),
      device(4),
    ];
    const [, , , last = device(4)] = devices;
    expect(positionIn(last, devices, "Work")).toBe(-2);
    expect(positionIn(last, devices, "New")).toBe(0);
    expect(positionIn(last, devices, null)).toBe(0);
  });

  it("are the same in other letters, and none for nothing", () => {
    expect(groupTyped("  ", ["Work"])).toBeNull();
    expect(groupTyped(" wORK ", ["Work"])).toBe("Work");
    expect(groupTyped("Living   room", ["Work"])).toBe("Living room");
  });
});

describe("a list", () => {
  it("has one of its items further up or down, never past the ends", () => {
    expect(moved(["a", "b", "c"], 2, -1)).toEqual(["a", "c", "b"]);
    expect(moved(["a", "b"], 0, -1)).toEqual(["a", "b"]);
    expect(moved(["a", "b"], 1, 1)).toEqual(["a", "b"]);
  });

  it("has two of its items in each other's place, whatever is between them", () => {
    expect(swapped(["a", "b", "c"], "a", "c")).toEqual(["c", "b", "a"]);
    expect(swapped(["a", "b"], "a", "a")).toEqual(["a", "b"]);
  });
});
