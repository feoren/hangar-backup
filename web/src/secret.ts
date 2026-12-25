// The secret of this session. A cookie goes to every port of the host, so it opens nothing alone;
// this is what the server asks for as well. `sessionStorage` belongs to one origin with its port and
// to one tab: a reload keeps the secret, and a new tab signs in anew.

const PLACE = "hangar-backup-session";
const HEADER = "x-hangar-backup-session";

function stored(): string | null {
  try {
    return sessionStorage.getItem(PLACE);
  } catch {
    return null;
  }
}

let secret = stored();

/** After signing in. */
export function keepSecret(given: string) {
  secret = given;
  try {
    sessionStorage.setItem(PLACE, given);
  } catch {
    // Without a place to keep it, signing in lasts until the page is loaded again.
  }
}

/** After signing out. */
export function forgetSecret() {
  secret = null;
  try {
    sessionStorage.removeItem(PLACE);
  } catch {
    // Nothing was kept then.
  }
}

/** `headers` with the secret, while there is one. */
export function withSecret(headers: HeadersInit | undefined): Headers {
  const all = new Headers(headers);
  if (secret !== null) all.set(HEADER, secret);
  return all;
}
