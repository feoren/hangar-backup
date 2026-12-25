// Signing in with a passkey (docs/http-api.md, "Passkeys"): the browser and the device make and keep
// the key, the server gets only its public half. Nothing of it is kept here.

import { get, nothing, send, signIn, withIdentity, type Answer, type Identity } from "./api";
import { list, number, object, optional, text } from "./check";
import type * as wire from "./wire";

/** As in the protocol (`MAX_PASSKEYS`, `MAX_PASSKEY_NAME_CHARS`). */
export const MAX_PASSKEYS = 10;
export const MAX_PASSKEY_NAME_CHARS = 40;
/** A challenge can be answered for five minutes; older than this it is asked for anew. */
const CHALLENGE_MS = 4 * 60_000;
/** ES256, EdDSA and RS256: what the server checks. */
const ALGORITHMS = [-7, -8, -257];

export interface Passkey {
  id: number;
  name: string;
  createdAt: number;
  lastUsedAt: number | null;
}

export interface Passkeys {
  /** `null` where the server has no name a passkey could belong to. */
  host: string | null;
  keys: Passkey[];
}

const passkey = object<wire.Passkey, Passkey>((value) => ({
  id: value("id", number),
  name: value("name", text),
  createdAt: value("created_at", number),
  lastUsedAt: value("last_used_at", optional(number)),
}));

/** Told in the window when they were changed elsewhere than on their card. */
export const PASSKEYS_CHANGED = "hangar-passkeys-changed";

export const fetchPasskeys = () =>
  get(
    "/passkeys",
    object<wire.Passkeys, Passkeys>((value) => ({
      host: value("host", optional(text)),
      keys: value("keys", list(passkey)),
    })),
  );

/** What a new passkey is made from; the server takes it once. */
export interface PasskeyCreation {
  challenge: string;
  host: string;
  userHandle: string;
  userName: string;
  exclude: string[];
}

export const beginPasskey = (identity: Identity) =>
  send(
    "POST",
    "/passkeys/begin",
    withIdentity(identity),
    object<wire.PasskeyCreation, PasskeyCreation>((value) => ({
      challenge: value("challenge", text),
      host: value("host", text),
      userHandle: value("user_handle", text),
      userName: value("user_name", text),
      exclude: value("exclude", list(text)),
    })),
  );

type Made = Omit<wire.NewPasskey, "name">;

export const savePasskey = (name: string, made: Made) =>
  send("POST", "/passkeys", { name, ...made } satisfies wire.NewPasskey, passkey);

export const removePasskey = (id: number, identity?: Identity) =>
  send("DELETE", `/passkeys/${String(id)}`, withIdentity(identity), nothing);

export interface PasskeyChallenge {
  challenge: string;
  host: string;
  askedMs: number;
}

export const fetchPasskeyChallenge = () =>
  send(
    "POST",
    "/passkeys/challenge",
    {},
    object<wire.PasskeyChallenge, PasskeyChallenge>((value) => ({
      challenge: value("challenge", text),
      host: value("host", text),
      askedMs: Date.now(),
    })),
  );

export const isFresh = ({ askedMs }: PasskeyChallenge) => Date.now() - askedMs < CHALLENGE_MS;

// The browser

/** A page that is not secure, or an old browser, has none of it. */
export const canPasskeys = () =>
  window.isSecureContext && typeof globalThis.PublicKeyCredential === "function";

/** The server takes a passkey only from a page of exactly its own name. A browser would make one
 * below it as well, which then opens nothing. */
export const isPageOf = (host: string) => location.hostname === host;

/** What the browser says no to. `cancelled` is the person, and no error. */
export type Refusal = "cancelled" | "certificate" | "known" | "failed";
export type FromBrowser<T> = { ok: true; value: T } | { ok: false; why: Refusal };

function refusalOf(error: unknown): Refusal {
  if (!(error instanceof Error)) return "failed";
  switch (error.name) {
    case "NotAllowedError":
      // Chromium says it this way when somebody went past the warning about the certificate.
      return /certificate/i.test(error.message) ? "certificate" : "cancelled";
    case "AbortError":
      return "cancelled";
    case "InvalidStateError":
      return "known";
    default:
      return "failed";
  }
}

export function toBase64Url(buffer: ArrayBuffer): string {
  const binary = Array.from(new Uint8Array(buffer), (byte) => String.fromCharCode(byte)).join("");
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
}

export const fromBase64Url = (said: string) =>
  Uint8Array.from(atob(said.replaceAll("-", "+").replaceAll("_", "/")), (one) => one.charCodeAt(0));

/** Has the device make a passkey, which asks for the finger, the face or the PIN. */
export async function createPasskey(creation: PasskeyCreation): Promise<FromBrowser<Made>> {
  try {
    const made = await navigator.credentials.create({
      publicKey: {
        challenge: fromBase64Url(creation.challenge),
        rp: { id: creation.host, name: "Hangar Backup" },
        user: {
          id: fromBase64Url(creation.userHandle),
          name: creation.userName,
          displayName: creation.userName,
        },
        pubKeyCredParams: ALGORITHMS.map((alg) => ({ type: "public-key", alg })),
        excludeCredentials: creation.exclude.map((id) => ({
          type: "public-key",
          id: fromBase64Url(id),
        })),
        authenticatorSelection: { residentKey: "required", userVerification: "required" },
        attestation: "none",
      },
    });
    if (!(made instanceof PublicKeyCredential)) return { ok: false, why: "failed" };
    const { response } = made;
    if (!(response instanceof AuthenticatorAttestationResponse))
      return { ok: false, why: "failed" };
    const publicKey = response.getPublicKey();
    if (publicKey === null) return { ok: false, why: "failed" };
    return {
      ok: true,
      value: {
        credential: toBase64Url(made.rawId),
        client_data: toBase64Url(response.clientDataJSON),
        authenticator_data: toBase64Url(response.getAuthenticatorData()),
        public_key: toBase64Url(publicKey),
        algorithm: response.getPublicKeyAlgorithm(),
      },
    };
  } catch (error) {
    return { ok: false, why: refusalOf(error) };
  }
}

/** Has the person choose one of the passkeys for this server; no name is needed for it. */
export async function askForPasskey({
  challenge,
  host,
}: PasskeyChallenge): Promise<FromBrowser<wire.PasskeyLogin>> {
  try {
    const used = await navigator.credentials.get({
      publicKey: {
        challenge: fromBase64Url(challenge),
        rpId: host,
        userVerification: "required",
      },
    });
    if (!(used instanceof PublicKeyCredential)) return { ok: false, why: "failed" };
    const { response } = used;
    if (!(response instanceof AuthenticatorAssertionResponse)) return { ok: false, why: "failed" };
    return {
      ok: true,
      value: {
        credential: toBase64Url(used.rawId),
        client_data: toBase64Url(response.clientDataJSON),
        authenticator_data: toBase64Url(response.authenticatorData),
        signature: toBase64Url(response.signature),
      },
    };
  } catch (error) {
    return { ok: false, why: refusalOf(error) };
  }
}

export const logInWithPasskey = (login: wire.PasskeyLogin): Promise<Answer<null>> =>
  signIn("/passkeys/login", login);

const DEVICES = [
  [/iPhone/, "iPhone"],
  [/iPad/, "iPad"],
  [/Android/, "Android"],
  [/CrOS/, "Chromebook"],
  [/Windows NT/, "Windows"],
  [/Macintosh/, "Mac"],
  [/Linux/, "Linux"],
] as const;

/** A first name for a passkey made in this browser, to be changed as somebody likes. */
export const deviceName = (agent: string) =>
  DEVICES.find(([pattern]) => pattern.test(agent))?.[1] ?? "";
