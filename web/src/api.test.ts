import { describe, expect, it } from "vitest";

import { parseErrorCode, parseSession } from "./api";

describe("parseSession", () => {
  it("takes the server's answer", () => {
    const answer = { state: "signed_out", server_version: "0.1.0", recovery_key_saved: false };
    expect(parseSession(answer)).toEqual({ state: "signed_out", serverVersion: "0.1.0" });
  });

  it("refuses anything else", () => {
    for (const value of [null, "x", {}, { state: "other", server_version: "1" }]) {
      expect(parseSession(value)).toBeNull();
    }
  });
});

describe("parseErrorCode", () => {
  it("knows its codes and calls every other one `other`", () => {
    expect(parseErrorCode({ code: "wrong_password", message: "" })).toBe("wrong_password");
    for (const value of [null, {}, { code: "internal" }]) {
      expect(parseErrorCode(value)).toBe("other");
    }
  });
});
