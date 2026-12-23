import { useState } from "react";

import { Icon } from "./Icon";
import { remember } from "./stored";
import { text } from "./text";

const root = document.documentElement;

/** The color of the browser's own bar and of the installed app's window. */
function showColor(theme: string) {
  const meta = document.querySelector('meta[name="theme-color"]');
  meta?.setAttribute("content", theme === "light" ? "#f2f0eb" : "#0d1118");
}

/** Dark or light, as the reader wants it. `public/theme.js` sets it before the page is drawn. */
export function ThemeSwitch() {
  const [dark, setDark] = useState(() => root.dataset["theme"] !== "light");
  return (
    <button
      type="button"
      role="switch"
      className="plain theme-switch"
      aria-checked={dark}
      title={text("theme.dark")}
      onClick={() => {
        const next = dark ? "light" : "dark";
        root.dataset["theme"] = next;
        showColor(next);
        remember("theme", next);
        setDark(!dark);
      }}
    >
      <Icon name={dark ? "moon" : "sun"} />
      <span className="label">{text("theme.dark")}</span>
      <span className="knob" />
    </button>
  );
}
