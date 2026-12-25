// A password to send along with something, easy to read aloud and to type from a phone.

/** Without letters and digits that look alike. 32 of them, so a byte picks each as often. */
const LETTERS = "abcdefghijkmnpqrstuvwxyz23456789";
const GROUPS = 4;
const PER_GROUP = 4;

/** 80 random bits, such as "k7wm-3hqx-r9pd-t2ub". */
export function suggestPassword(): string {
  const random = crypto.getRandomValues(new Uint8Array(GROUPS * PER_GROUP));
  const letters = Array.from(random, (byte) => LETTERS.charAt(byte % LETTERS.length));
  return Array.from({ length: GROUPS }, (_, at) =>
    letters.slice(at * PER_GROUP, (at + 1) * PER_GROUP).join(""),
  ).join("-");
}
