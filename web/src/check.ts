// Answers come in as `unknown`. These take them apart and throw when something is not what it
// should be; `api.ts` turns that into an error for the reader. What the server sends is written down
// in `wire.ts`, which is made from its own types: a field that is not there, has another type or may
// be missing does not compile here.

declare const READS: unique symbol;

/** Makes a `T` of an answer, or throws. `W` is what it reads, as the server writes it: a check of
 * less than the server may send fits nowhere, one of more fits. */
export interface Check<T, W = never> {
  (value: unknown): T;
  /** Only for the compiler; never there. */
  readonly [READS]?: (wire: W) => void;
}

export class WrongAnswer extends Error {}

const wrong = (what: string): never => {
  throw new WrongAnswer(`not ${what}`);
};

export const text: Check<string, string> = (value) =>
  typeof value === "string" ? value : wrong("a text");

export const number: Check<number, number> = (value) =>
  typeof value === "number" ? value : wrong("a number");

export const flag: Check<boolean, boolean> = (value) =>
  typeof value === "boolean" ? value : wrong("true or false");

/** The server sends what is missing as `null` or leaves it out. */
export const optional =
  <T, W>(check: Check<T, W>): Check<T | null, W | null | undefined> =>
  (value) =>
    value === null || value === undefined ? null : check(value);

export const list =
  <T, W>(check: Check<T, W>): Check<T[], W[]> =>
  (value) =>
    Array.isArray(value) ? value.map((item: unknown) => check(item)) : wrong("a list");

/** `others` are words the server has too and never sends here: they are refused like any other. The
 * lists are type parameters as a whole, so that a missing word is an error and not guessed. */
export const oneOf =
  <const Known extends readonly string[], const Others extends readonly string[] = readonly []>(
    known: Known,
    // eslint-disable-next-line @typescript-eslint/no-unused-vars -- said for the compiler
    others?: Others,
  ): Check<Known[number], Known[number] | Others[number]> =>
  (value) => {
    const same = (one: Known[number]) => one === value;
    return known.find(same) ?? wrong(known.join(" or "));
  };

/** Reads a field of an object that the server writes as `W`. */
export interface Fields<W> {
  <K extends keyof W & string, T>(name: K, check: Check<T, W[K]>): T;
  /** The object itself, for what several have in common. */
  all: <T>(check: Check<T, W>) => T;
}

function fieldsOf(value: unknown): Fields<never> {
  if (typeof value !== "object" || value === null) return wrong("an object");
  const read = <T>(name: string, check: Check<T>): T => check(Reflect.get(value, name));
  const all = <T>(check: Check<T>): T => check(value);
  return Object.assign(read, { all });
}

/** An object that the server writes as `W`. */
export const object =
  <W, T>(build: (value: Fields<W>) => T): Check<T, W> =>
  (value) =>
    build(fieldsOf(value));

/** How to read each kind of a `W` that `Tag` tells apart; `null` for one that never comes here. */
type Kinds<W, Tag extends keyof W, T> = {
  [V in W[Tag] & string]: ((value: Fields<Extract<W, Record<Tag, V>>>) => T) | null;
};

/** An object that the server writes as one of several kinds. */
export function tagged<W, Tag extends keyof W & string, T>(
  tag: Tag,
  kinds: Kinds<W, Tag, T>,
): Check<T, W>;
export function tagged<T>(
  tag: string,
  kinds: Record<string, ((value: Fields<never>) => T) | null>,
): Check<T> {
  const known = new Map(Object.entries(kinds));
  return (value) => {
    const fields = fieldsOf(value);
    const read = known.get(object<Record<string, string>, string>((all) => all(tag, text))(value));
    return read ? read(fields) : wrong([...known.keys()].join(" or "));
  };
}
