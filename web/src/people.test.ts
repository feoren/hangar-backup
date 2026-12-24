import { afterEach, expect, it, vi } from "vitest";

import { fetchDevices } from "./api";
import { fetchActivity, fetchLock, fetchMembers, lowerLock } from "./people";
import { DEVICE, serve } from "./testing";

afterEach(() => {
  vi.restoreAllMocks();
});

it("reads members, the activity and the lock period", async () => {
  serve(({ path }) => {
    if (path === "/members") {
      return Response.json([
        { id: 1, name: "Mara", state: "invited", devices: [1], second_factor: false },
      ]);
    }
    if (path.startsWith("/activity")) {
      return Response.json([{ id: 9, at: 5, role: "admin", deed: "backups_deleted", count: 2 }]);
    }
    return Response.json({ days: 14, lowering: { days: null, from: 7 }, locked: 3 });
  });
  expect(await fetchMembers()).toMatchObject({
    ok: true,
    value: [{ name: "Mara", state: "invited", lastSeenAt: null, invitedUntil: null }],
  });
  expect(await fetchActivity(null)).toMatchObject({
    ok: true,
    value: [{ deed: "backups_deleted", member: null, about: null, count: 2 }],
  });
  expect(await fetchLock()).toEqual({
    ok: true,
    value: { days: 14, lowering: { days: null, from: 7 }, locked: 3 },
  });
});

it("refuses answers of another shape", async () => {
  vi.spyOn(console, "error").mockReturnValue();
  serve(() => Response.json([{ id: 1, name: "Mara", state: "gone", devices: ["1"] }]));
  expect(await fetchMembers()).toEqual({ ok: false, error: "other" });
  serve(() => Response.json([{ id: 9, at: 5, role: "admin", deed: "something_else" }]));
  expect(await fetchActivity(3)).toEqual({ ok: false, error: "other" });
});

it("carries until when something is locked", async () => {
  serve(() => Response.json({ code: "locked", until: 1_800_000_000 }, { status: 409 }));
  expect(await lowerLock(3)).toEqual({ ok: false, error: "locked", until: 1_800_000_000 });
});

it("takes a device of an older server for one that is neither detached nor up to it", async () => {
  serve(() => Response.json([DEVICE]));
  expect(await fetchDevices()).toMatchObject({
    ok: true,
    value: [{ detached: false, canNoLinks: false }],
  });
});
