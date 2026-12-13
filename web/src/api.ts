// The server's routes (docs/http-api.md). Answers come in as `unknown` and are checked here.

const SESSION_STATES = ["setup", "signed_out", "signed_in"] as const;
export type SessionState = (typeof SESSION_STATES)[number];

export interface SessionInfo {
  state: SessionState;
  serverVersion: string;
}

export function parseSession(value: unknown): SessionInfo | null {
  if (typeof value !== "object" || value === null) return null;
  if (!("state" in value) || !("server_version" in value)) return null;
  const { server_version: serverVersion } = value;
  const state = SESSION_STATES.find((known) => known === value.state);
  return state && typeof serverVersion === "string" ? { state, serverVersion } : null;
}

/** The session, or `null` when the server does not answer properly. */
export async function fetchSession(): Promise<SessionInfo | null> {
  try {
    const response = await fetch("/api/v1/session");
    return response.ok ? parseSession(await response.json()) : null;
  } catch {
    return null;
  }
}

/** The error codes this interface has a text for; every other one is `other`. */
const ERROR_CODES = [
  "wrong_code",
  "wrong_password",
  "too_many_attempts",
  "already_set_up",
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number] | "other";

export function parseErrorCode(value: unknown): ErrorCode {
  if (typeof value !== "object" || value === null || !("code" in value)) return "other";
  return ERROR_CODES.find((known) => known === value.code) ?? "other";
}

/** Sends a request that changes something; `null` means it worked. */
async function post(path: string, body: object): Promise<ErrorCode | null> {
  try {
    const response = await fetch(`/api/v1${path}`, {
      method: "POST",
      // The server refuses requests without it: another website cannot send it.
      headers: { "content-type": "application/json", "x-hangar-backup": "1" },
      body: JSON.stringify(body),
    });
    return response.ok ? null : parseErrorCode(await response.json());
  } catch {
    return "other";
  }
}

export const setUp = (setupCode: string, password: string) =>
  post("/setup", { setup_code: setupCode, password });

export const logIn = (password: string) => post("/login", { password });

export const logOut = () => post("/logout", {});
