// The checks of the answers: what they let through, and that they fit the types of the server. The
// second half is the compiler's: `tsc` fails on a `@ts-expect-error` that expects nothing.

import { expect, it } from "vitest";

import { flag, list, number, object, oneOf, optional, tagged, text, WrongAnswer } from "./check";
import type * as wire from "./wire";

const refuses = (check: (value: unknown) => unknown, ...values: unknown[]) => {
  for (const value of values) expect(() => check(value)).toThrow(WrongAnswer);
};

const partition = object<Pick<wire.DiskPartition, "number" | "file_system">, unknown>((value) => ({
  number: value("number", number),
  fileSystem: value("file_system", optional(text)),
}));

const order = tagged<wire.UpdateOrder, "state", number | null>("state", {
  waiting: () => null,
  failed: (value) => value("at_ms", number),
});

it("lets nothing through that is not what it should be", () => {
  refuses(text, 1, null, undefined, {});
  refuses(number, "1", null, undefined, true);
  refuses(flag, "true", 0, null, undefined);
  refuses(list(number), null, {}, "1", [1, "2"]);
  refuses(optional(number), "1", false);
  refuses(oneOf(["a", "b"]), "c", null, 0, "toString");
  refuses(partition, null, undefined, "x", 1, {}, { number: "1" }, { number: 1, file_system: 2 });
});

it("takes what is missing and what is `null` for the same", () => {
  for (const given of [{ number: 1 }, { number: 1, file_system: null }]) {
    expect(partition(given)).toEqual({ number: 1, fileSystem: null });
  }
});

it("reads each kind by its own fields and knows no others", () => {
  expect(order({ state: "waiting" })).toBeNull();
  expect(order({ state: "failed", at_ms: 5 })).toBe(5);
  refuses(order, null, {}, { state: "failed" }, { state: "done" }, { state: "constructor" });
  refuses(order, { state: null }, { state: ["waiting"] });
});

it("refuses a kind and a word that never come here", () => {
  const result = tagged<wire.UpdateOrder, "state", string>("state", {
    waiting: () => "waiting",
    failed: null,
  });
  refuses(result, { state: "failed", at_ms: 1 });
  refuses(oneOf(["admin"], ["device"]), "device");
});

it("does not compile once the server sends something else", () => {
  const checks = [
    // @ts-expect-error -- there is no such field
    object<wire.Pause, unknown>((value) => value("until", optional(number))),
    // @ts-expect-error -- it is a number
    object<wire.Pause, unknown>((value) => value("since_ms", text)),
    // @ts-expect-error -- it may be null
    object<wire.Pause, unknown>((value) => value("until_ms", number)),
    // @ts-expect-error -- it may be missing
    object<wire.DiskInfo, unknown>((value) => value("no_backup", text)),
    // @ts-expect-error -- it may be another word
    object<wire.Pause, unknown>((value) => value("by", oneOf(["admin"]))),
    // @ts-expect-error -- the list holds something else
    object<wire.DiskList, unknown>((value) => value("disks", list(partitionOnly))),
    // @ts-expect-error -- it may be of another kind
    tagged<wire.UpdateOrder, "state", null>("state", { waiting: () => null }),
  ];
  expect(checks).toHaveLength(7);
});

const partitionOnly = object<wire.DiskPartition, number>((value) => value("offset", number));
