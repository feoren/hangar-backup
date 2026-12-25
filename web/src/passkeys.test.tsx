// Passkeys: only where browser and server can, and nothing of them stays in the page's storage.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { App } from "./App";
import { PasskeyCard } from "./PasskeyCard";
import { deviceName, fromBase64Url, toBase64Url } from "./passkeys";
import {
  clear,
  click,
  problem,
  sent,
  serve,
  serveInvented,
  settle,
  show,
  shown,
  type as typeIn,
  keptHere,
} from "./testing";
import { SecondFactorCard } from "./SecondFactor";
import { text } from "./text";

const bytes = (...some: number[]) => Uint8Array.from(some).buffer;

class Credential {
  rawId = bytes(251, 255);
  constructor(readonly response: unknown) {}
}
class Attestation {
  clientDataJSON = bytes(1);
  getPublicKey = () => bytes(2);
  getAuthenticatorData = () => bytes(3);
  getPublicKeyAlgorithm = () => -7;
}
class Assertion {
  clientDataJSON = bytes(1);
  authenticatorData = bytes(2);
  signature = bytes(3);
}

const create = vi.fn();
const get = vi.fn();
const HOST = location.hostname;
const cancelled = () => Promise.reject(new DOMException("The person said no.", "NotAllowedError"));

function withPasskeys() {
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("PublicKeyCredential", Credential);
  vi.stubGlobal("AuthenticatorAttestationResponse", Attestation);
  vi.stubGlobal("AuthenticatorAssertionResponse", Assertion);
  vi.stubGlobal("navigator", {
    userAgent: "Mozilla/5.0 (Windows NT 10.0)",
    maxTouchPoints: 0,
    language: "en",
    languages: ["en"],
    credentials: { create, get },
  });
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  history.replaceState(null, "", "/");
  create.mockReset().mockResolvedValue(new Credential(new Attestation()));
  get.mockReset().mockResolvedValue(new Credential(new Assertion()));
});
afterEach(() => {
  clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const field = (at = 0) => {
  const input = document.querySelectorAll<HTMLInputElement>("dialog input")[at];
  if (!input) throw new Error("no field");
  return input;
};
const submit = async () => {
  act(() => {
    document.querySelector<HTMLFormElement>("dialog form")?.requestSubmit();
  });
  await settle();
};
const button = (label: string) =>
  [...document.querySelectorAll("button")].find((one) => one.textContent === label);

it("writes bytes the way the server reads them, and back", () => {
  expect(toBase64Url(bytes(251, 255, 1))).toBe("-_8B");
  expect([...fromBase64Url("-_8B")]).toEqual([251, 255, 1]);
});

it("suggests what the device is called", () => {
  expect(deviceName("Mozilla/5.0 (Linux; Android 15)")).toBe("Android");
  expect(deviceName("something else")).toBe("");
});

describe("the card", () => {
  it.each([
    [null, () => text("passkeys.no_host")],
    ["other.example.org", () => text("passkeys.other_host", { host: "other.example.org" })],
  ])("says why there can be none with the host %s", async (host, why) => {
    withPasskeys();
    serveInvented({ host });
    await show(<PasskeyCard />);
    expect(shown()).toContain(why());
    expect(button(text("passkeys.add"))).toBeUndefined();
    // What is there can still be taken away.
    expect(shown()).toContain("iPhone");
  });

  it("takes a page below the name of the server for another one, as the server does", async () => {
    withPasskeys();
    vi.spyOn(location, "hostname", "get").mockReturnValue("backup.example.org");
    serveInvented({ host: "example.org" });
    await show(<PasskeyCard />);
    expect(shown()).toContain(text("passkeys.other_host", { host: "example.org" }));
    expect(button(text("passkeys.add"))).toBeUndefined();
  });

  it("says so in a browser that knows none", async () => {
    serveInvented({ host: HOST });
    await show(<PasskeyCard />);
    expect(shown()).toContain(text("passkeys.no_browser"));
    expect(button(text("passkeys.add"))).toBeUndefined();
  });

  it("is not there with a server that does not know passkeys", async () => {
    serve(() => undefined);
    await show(<PasskeyCard />);
    expect(shown()).toBe("");
  });

  const begin = async () => {
    await click(text("passkeys.add"));
    typeIn(field(), "my password");
    await submit();
  };

  it("adds one after the password, with a name", async () => {
    withPasskeys();
    serveInvented({ host: HOST });
    await show(<PasskeyCard />);
    await begin();
    expect(field().value).toBe("Windows");
    typeIn(field(), "Desk");
    await submit();
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      publicKey: {
        rp: { id: HOST },
        authenticatorSelection: { residentKey: "required", userVerification: "required" },
      },
    });
    expect(sent.at(-1)).toMatchObject({
      path: "/passkeys",
      body: { name: "Desk", credential: "-_8", public_key: "Ag", algorithm: -7 },
    });
    expect(document.querySelector("dialog")).toBeNull();
    expect(shown()).toContain(text("passkeys.added", { name: "Desk" }));
    expect(keptHere()).not.toContain("password");
  });

  it("takes a cancelled one for no error, and tells of a real one", async () => {
    withPasskeys();
    serveInvented({ host: HOST });
    await show(<PasskeyCard />);
    await begin();
    create.mockImplementationOnce(cancelled);
    await submit();
    expect(document.querySelector("dialog [role=alert]")?.textContent).toBe("");
    create.mockRejectedValueOnce(new DOMException("There already.", "InvalidStateError"));
    await submit();
    expect(shown()).toContain(text("passkey.known"));
    expect(sent.some(({ path }) => path === "/passkeys")).toBe(false);
  });

  it("starts again from the password when it was not saved", async () => {
    withPasskeys();
    serveInvented({ host: HOST }, ({ method, path }) =>
      method === "POST" && path === "/passkeys" ? problem(409, "not_begun") : undefined,
    );
    await show(<PasskeyCard />);
    await begin();
    await submit();
    expect(shown()).toContain(text("passkeys.again"));
    expect(button(text("passkeys.create"))).toBeUndefined();
  });

  it("removes one after a question", async () => {
    serveInvented();
    await show(<PasskeyCard />);
    const remove = document.querySelector<HTMLElement>(`[aria-label="${text("remove")}: iPhone"]`);
    act(() => remove?.click());
    expect(shown()).toContain(text("passkeys.remove.title", { name: "iPhone" }));
    expect(sent).toEqual([]);
    const confirm = [...document.querySelectorAll<HTMLElement>("dialog button")].at(-1);
    act(() => confirm?.click());
    await settle();
    expect(sent).toMatchObject([{ method: "DELETE", path: "/passkeys/2" }]);
    expect(shown()).toContain(text("passkeys.removed", { name: "iPhone" }));
    expect(document.querySelectorAll(".shares li")).toHaveLength(1);
  });
});

describe("signing in", () => {
  /** Signed out until the passkey was taken. */
  const serveOut = (host: string | null, login?: () => Response) => {
    let out = true;
    serveInvented({ host }, ({ path }) => {
      if (path === "/passkeys/login" && login) return login();
      if (path === "/passkeys/login") out = false;
      return path === "/session" && out
        ? Response.json({
            state: "signed_out",
            server_version: null,
            recovery_key_saved: true,
            role: null,
            name: null,
            has_members: false,
          })
        : undefined;
    });
  };

  it("goes with a passkey, without a name and a password", async () => {
    withPasskeys();
    serveOut(HOST);
    await show(<App />);
    await click(text("passkey.login"));
    expect(get.mock.calls[0]?.[0]).toMatchObject({
      publicKey: { rpId: HOST, userVerification: "required" },
    });
    expect(sent.at(-1)).toMatchObject({
      path: "/passkeys/login",
      body: { credential: "-_8", client_data: "AQ", authenticator_data: "Ag", signature: "Aw" },
    });
    expect(document.querySelector("nav")).not.toBeNull();
  });

  it("is not offered where it cannot work", async () => {
    serveOut(HOST);
    await show(<App />);
    expect(button(text("passkey.login"))).toBeUndefined();
    // Not even asked for.
    expect(sent).toEqual([]);
    clear();
    withPasskeys();
    for (const host of [null, "other.example.org"]) {
      serveOut(host);
      await show(<App />);
      expect(document.querySelector("input[type=password]")).not.toBeNull();
      expect(button(text("passkey.login"))).toBeUndefined();
      clear();
    }
    vi.spyOn(location, "hostname", "get").mockReturnValue(`backup.${HOST}`);
    serveOut(HOST);
    await show(<App />);
    expect(document.querySelector("input[type=password]")).not.toBeNull();
    expect(button(text("passkey.login"))).toBeUndefined();
  });

  it("stays quiet when somebody closes the window of the browser", async () => {
    withPasskeys();
    serveOut(HOST);
    get.mockImplementationOnce(cancelled);
    await show(<App />);
    await click(text("passkey.login"));
    expect(document.querySelector(".passkey-login [role=alert]")).toBeNull();
    expect(sent.some(({ path }) => path === "/passkeys/login")).toBe(false);
  });

  it("explains a certificate the browser does not trust", async () => {
    withPasskeys();
    serveOut(HOST);
    get.mockRejectedValueOnce(
      new DOMException(
        "WebAuthn is not supported on sites with TLS certificate errors.",
        "NotAllowedError",
      ),
    );
    await show(<App />);
    await click(text("passkey.login"));
    expect(document.querySelector(".passkey-login [role=alert]")?.textContent).toBe(
      text("passkey.certificate"),
    );
  });

  it("says that it did not work and asks for a new challenge the next time", async () => {
    withPasskeys();
    serveOut(HOST, () => problem(403, "passkey"));
    await show(<App />);
    await click(text("passkey.login"));
    expect(shown()).toContain(text("passkey.refused"));
    await click(text("passkey.login"));
    expect(sent.filter(({ path }) => path === "/passkeys/challenge")).toHaveLength(2);
  });
});

describe("turning the second factor on", () => {
  const open = async () => {
    await show(<SecondFactorCard />);
    await click(text("factor.enable"));
  };

  it("says first that the passkeys have to be made again", async () => {
    serveInvented();
    await open();
    expect(shown()).toContain(text("passkeys.factor"));
  });

  it("says nothing of them where there are none", async () => {
    serveInvented({}, ({ method, path }) =>
      method === "GET" && path === "/passkeys"
        ? new Response(JSON.stringify({ host: HOST, keys: [] }))
        : undefined,
    );
    await open();
    expect(shown()).toContain(text("factor.begin"));
    expect(shown()).not.toContain(text("passkeys.factor"));
  });

  it("takes them off their card at once", async () => {
    withPasskeys();
    serveInvented();
    await show(
      <>
        <SecondFactorCard />
        <PasskeyCard />
      </>,
    );
    expect(shown()).toContain("iPhone");
    await click(text("factor.enable"));
    typeIn(field(), "password");
    await submit();
    typeIn(field(), "123456");
    await submit();
    expect(shown()).toContain(text("factor.codes"));
    expect(shown()).not.toContain("iPhone");
  });
});
