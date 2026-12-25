import { useLayoutEffect, useRef } from "react";

import { Icon } from "./Icon";
import { text } from "./text";

interface MovingProps {
  name: string;
  isFirst: boolean;
  isLast: boolean;
  move: (by: 1 | -1) => void;
}

/** Two buttons that move an item of a list up and down. They go along with it, and so does the
 * focus: whoever uses the keys can press again. */
export function Moving({ name, isFirst, isLast, move }: MovingProps) {
  const pressed = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    pressed.current?.focus();
    pressed.current = null;
  });
  return (
    <span className="moving">
      {([-1, 1] as const).map((by) => {
        const isEnd = by === -1 ? isFirst : isLast;
        const label = text(by === -1 ? "arrange.up" : "arrange.down", { name });
        return (
          <button
            key={by}
            type="button"
            className="quiet"
            aria-label={label}
            title={label}
            // Not `disabled`: at the end the focus would be lost.
            aria-disabled={isEnd}
            onClick={(event) => {
              if (isEnd) return;
              pressed.current = event.currentTarget;
              move(by);
            }}
          >
            <Icon name={by === -1 ? "up" : "down"} />
          </button>
        );
      })}
    </span>
  );
}
