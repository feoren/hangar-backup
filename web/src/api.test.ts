import { afterEach, expect, it, vi } from "vitest";

import { fetchSession, onSignedOut, parseErrorCode, renameDevice } from "./api";
import { problem, serve } from "./testing";

afterEach(() => {
  onSignedOut(() => undefined);
});

it("takes the server's answer", async () => {
  serve(() =>
    Response.json({ state: "signed_out", server_version: "0.1.0", recovery_key_saved: false }),
  );
  expect(await fetchSession()).toEqual({
    ok: true,
    value: { state: "signed_out", serverVersion: "0.1.0", recoveryKeySaved: false },
  });
});

it("refuses an answer of another shape", async () => {
  const log = vi.spyOn(console, "error").mockReturnValue();
  for (const body of [null, "x", {}, { state: "other", server_version: "1" }]) {
    serve(() => Response.json(body));
    expect(await fetchSession()).toEqual({ ok: false, error: "other" });
  }
  log.mockRestore();
});

it("tells when the server is gone and when the session is over", async () => {
  const over = vi.fn();
  onSignedOut(over);
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("no network")));
  expect(await fetchSession()).toEqual({ ok: false, error: "unreachable" });
  expect(over).not.toHaveBeenCalled();
  serve(() => problem(401, "signed_out"));
  expect(await renameDevice(1, "x")).toEqual({ ok: false, error: "signed_out" });
  expect(over).toHaveBeenCalledOnce();
});

it("knows its codes and calls every other one `other`", () => {
  expect(parseErrorCode({ code: "wrong_password", message: "" })).toBe("wrong_password");
  for (const value of [null, {}, { code: "internal" }]) {
    expect(parseErrorCode(value)).toBe("other");
  }
});
