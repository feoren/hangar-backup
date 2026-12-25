// How the overview looks in this browser: how large the computers are, and which cards there are in
// which order. What has to be done is no card: it always stands at the top.

import { remember, rememberedValue } from "./stored";

/** The cards that can be moved, in the order they have before anybody does. */
export const CARDS = ["protection", "devices", "storage"] as const;
export type Card = (typeof CARDS)[number];

/** Without the computers it would be no overview. */
export const canHide = (card: Card) => card !== "devices";

export interface View {
  compact: boolean;
  /** All of them, also the hidden ones. */
  order: Card[];
  hidden: Card[];
}

export const PLAIN_VIEW: View = { compact: false, order: [...CARDS], hidden: [] };

const cardsIn = (value: unknown): Card[] =>
  Array.isArray(value) ? CARDS.filter((card) => value.includes(card)) : [];

/** Whatever the browser kept, also of an older or a newer version: a card it does not know goes
 * where it would be without any choice. */
export function viewOf(stored: unknown): View {
  if (typeof stored !== "object" || stored === null) return PLAIN_VIEW;
  const [size, order, hidden] = ["size", "order", "hidden"].map(
    (key): unknown => Object.getOwnPropertyDescriptor(stored, key)?.value,
  );
  const known = cardsIn(order);
  const listed: unknown[] = Array.isArray(order) ? order : [];
  const ordered = known.sort((one, other) => listed.indexOf(one) - listed.indexOf(other));
  CARDS.forEach((card, at) => {
    if (ordered.includes(card)) return;
    const before = CARDS.slice(0, at)
      .filter((other) => ordered.includes(other))
      .at(-1);
    ordered.splice(before === undefined ? 0 : ordered.indexOf(before) + 1, 0, card);
  });
  return { compact: size === "compact", order: ordered, hidden: cardsIn(hidden).filter(canHide) };
}

export const rememberedView = () => viewOf(rememberedValue("overview"));

export function rememberView({ compact, order, hidden }: View) {
  remember("overview", JSON.stringify({ size: compact ? "compact" : "large", order, hidden }));
}

export const isPlain = (view: View) =>
  !view.compact && view.hidden.length === 0 && view.order.every((card, at) => card === CARDS[at]);
