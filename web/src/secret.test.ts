// The secret of this tab: what signs in gives it, every request carries it, signing out ends it.

import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { fetchSession, logIn, logOut, setUp, ticketed, tryDownload } from "./api";
import { join } from "./people";
import { forgetSecret } from "./secret";

const HEADER = "x-hangar-backup-session";
const FILE = "/api/v1/snapshots/7/file?path=a.txt";

/** The secret of every request, oldest first. */
let carried: (string | null)[] = [];
let bodies: unknown[] = [];

function answer(given: () => Response) {
  vi.stubGlobal("fetch", (_: string, init?: RequestInit) => {
    carried.push(new Headers(init?.headers).get(HEADER));
    bodies.push(typeof init?.body === "string" ? JSON.parse(init.body) : null);
    return Promise.resolve(given());
  });
}

beforeEach(() => {
  forgetSecret();
  carried = [];
  bodies = [];
});
afterEach(() => {
  forgetSecret();
  vi.restoreAllMocks();
});

it.each([
  ["signing in", () => logIn("", "correct horse", "")],
  ["setting up", () => setUp("CODE", "correct horse")],
  ["taking an invite", () => join("CODE", "correct horse")],
])("comes with %s and goes with every request after it", async (_, signIn) => {
  answer(() => Response.json({ secret: "one" }));
  expect(await signIn()).toEqual({ ok: true, value: null });
  await fetchSession();
  await tryDownload(FILE);
  expect(carried).toEqual([null, "one", "one"]);
  expect(sessionStorage.getItem("hangar-backup-session")).toBe("one");
});

it("stays when a sign-in is refused, and is not taken from an answer without one", async () => {
  answer(() => Response.json({ secret: "one" }));
  await logIn("", "right", "");
  answer(() => Response.json({ code: "wrong_password" }, { status: 401 }));
  expect(await logIn("", "wrong", "")).toMatchObject({ ok: false, error: "wrong_password" });
  answer(() => Response.json({}));
  expect(await logIn("", "right", "")).toMatchObject({ ok: false });
  await fetchSession();
  expect(carried.at(-1)).toBe("one");
});

it("goes with signing out, once the server has done it", async () => {
  answer(() => Response.json({ secret: "one" }));
  await logIn("", "right", "");
  answer(() => Response.json({ code: "busy" }, { status: 503 }));
  await logOut();
  expect(sessionStorage).toHaveLength(1);
  answer(() => new Response(null, { status: 204 }));
  await logOut();
  expect(sessionStorage).toHaveLength(0);
  await fetchSession();
  expect(carried).toEqual([null, "one", "one", null]);
});

it("goes with signing out also when the server no longer knows the session", async () => {
  answer(() => Response.json({ secret: "one" }));
  await logIn("", "right", "");
  answer(() => Response.json({ code: "signed_out" }, { status: 401 }));
  await logOut();
  expect(sessionStorage).toHaveLength(0);
});

it("lasts until the page is loaded again when the browser keeps nothing", async () => {
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new DOMException("", "QuotaExceededError");
  });
  answer(() => Response.json({ secret: "one" }));
  await logIn("", "right", "");
  await fetchSession();
  expect(carried).toEqual([null, "one"]);
});

it("never goes into an address: the browser loads with a ticket for that address", async () => {
  answer(() => Response.json({ ticket: "once" }));
  expect(await ticketed(FILE)).toEqual({ ok: true, value: `${FILE}&ticket=once` });
  expect(await ticketed("/api/v1/snapshots/7/image/file")).toEqual({
    ok: true,
    value: "/api/v1/snapshots/7/image/file?ticket=once",
  });
  expect(bodies[0]).toEqual({ address: "/snapshots/7/file?path=a.txt" });
});
