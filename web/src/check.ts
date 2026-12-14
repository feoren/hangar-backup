// Answers come in as `unknown`. These take them apart and throw when something is not what it
// should be; `api.ts` turns that into an error for the reader.

export type Check<T> = (value: unknown) => T;

export class WrongAnswer extends Error {}

const wrong = (what: string): never => {
  throw new WrongAnswer(`not ${what}`);
};

export const text: Check<string> = (value) => (typeof value === "string" ? value : wrong("a text"));

export const number: Check<number> = (value) =>
  typeof value === "number" ? value : wrong("a number");

export const flag: Check<boolean> = (value) =>
  typeof value === "boolean" ? value : wrong("true or false");

/** The server sends what is missing as `null` or leaves it out. */
export const optional =
  <T>(check: Check<T>): Check<T | null> =>
  (value) =>
    value === null || value === undefined ? null : check(value);

export const list =
  <T>(check: Check<T>): Check<T[]> =>
  (value) =>
    Array.isArray(value) ? value.map((item: unknown) => check(item)) : wrong("a list");

export const oneOf =
  <T extends string>(known: readonly T[]): Check<T> =>
  (value) =>
    known.find((one) => one === value) ?? wrong(known.join(" or "));

export function field<T>(value: unknown, name: string, check: Check<T>): T {
  if (typeof value !== "object" || value === null) return wrong("an object");
  const found: unknown = Reflect.get(value, name);
  return check(found);
}
