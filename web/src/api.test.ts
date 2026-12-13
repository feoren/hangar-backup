import { describe, expect, it } from "vitest";

import { parseHealth } from "./api";

describe("parseHealth", () => {
  it("takes the server's answer", () => {
    expect(parseHealth({ version: "0.1.0", protocol_version: 1 })).toEqual({
      version: "0.1.0",
      protocolVersion: 1,
    });
  });

  it("refuses anything else", () => {
    for (const value of [null, "x", {}, { version: 1, protocol_version: 1 }]) {
      expect(parseHealth(value)).toBeNull();
    }
  });
});
