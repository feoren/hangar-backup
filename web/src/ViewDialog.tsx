import { useState } from "react";

import { count } from "./format";
import type { MessageKey } from "./i18n";
import { swapped } from "./look";
import { Moving } from "./Moving";
import { canHide, isPlain, PLAIN_VIEW, type Card, type View } from "./overviewView";
import { text } from "./text";
import { Dialog } from "./ui";

const CARD_NAMES: Record<Card, MessageKey> = {
  protection: "protect",
  devices: "devices",
  storage: "stat.used",
};

interface ViewDialogProps {
  view: View;
  change: (view: View) => void;
  /** The cards there are for whoever is signed in. */
  cards: readonly Card[];
  /** To the order of the computers, for whoever may change it. */
  arrange: (() => void) | undefined;
  close: () => void;
}

/** How the overview looks in this browser. Everything holds at once, so it can be seen behind. */
export function ViewDialog({ view, change, cards, arrange, close }: ViewDialogProps) {
  const [said, setSaid] = useState("");
  const shown = view.order.filter((card) => cards.includes(card));
  return (
    <Dialog title={text("files.view")} close={close}>
      <div className="view-choice">
        <h3 id="view-size">{text("devices")}</h3>
        <div className="segments" role="group" aria-labelledby="view-size">
          {[false, true].map((compact) => (
            <button
              key={String(compact)}
              type="button"
              aria-pressed={view.compact === compact}
              onClick={() => {
                change({ ...view, compact });
              }}
            >
              {text(compact ? "view.compact" : "view.large")}
            </button>
          ))}
        </div>
      </div>
      {shown.length > 1 && (
        <div className="view-cards">
          <h3 id="view-cards">{text("view.cards")}</h3>
          <ul className="arrange" aria-labelledby="view-cards">
            {shown.map((card, at) => {
              const name = text(CARD_NAMES[card]);
              return (
                <li key={card} className="arrange-line">
                  <label className="choice">
                    <input
                      type="checkbox"
                      checked={!view.hidden.includes(card)}
                      disabled={!canHide(card)}
                      onChange={(event) => {
                        const others = view.hidden.filter((other) => other !== card);
                        change({
                          ...view,
                          hidden: event.target.checked ? others : [...others, card],
                        });
                      }}
                    />
                    <span>{name}</span>
                  </label>
                  <Moving
                    name={name}
                    isFirst={at === 0}
                    isLast={at === shown.length - 1}
                    move={(by) => {
                      // Within all of them: a card this account does not have keeps its place.
                      const order = swapped(view.order, card, shown[at + by] ?? card);
                      change({ ...view, order });
                      setSaid(
                        text("arrange.moved", {
                          name,
                          place: count(at + by + 1),
                          all: count(shown.length),
                        }),
                      );
                    }}
                  />
                </li>
              );
            })}
          </ul>
          <p className="muted">{text("view.fixed")}</p>
        </div>
      )}
      <p className="muted">{text("view.here")}</p>
      {arrange && (
        <div className="view-arrange">
          <button type="button" className="quiet" onClick={arrange}>
            {text("arrange")}
          </button>
        </div>
      )}
      <p role="status" className="unseen">
        {said}
      </p>
      <div className="actions">
        <button
          type="button"
          className="quiet"
          aria-disabled={isPlain(view)}
          onClick={() => {
            change(PLAIN_VIEW);
            setSaid(text("view.reset.done"));
          }}
        >
          {text("view.reset")}
        </button>
        <button type="button" onClick={close}>
          {text("close")}
        </button>
      </div>
    </Dialog>
  );
}
