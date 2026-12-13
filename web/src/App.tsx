import { useEffect, useState } from "react";

import { fetchHealth, type Health } from "./api";
import { pickLanguage, translate } from "./i18n";

const language = pickLanguage(navigator.languages);

export function App() {
  // `undefined` while the answer is on its way, `null` when there is none.
  const [health, setHealth] = useState<Health | null>();

  useEffect(() => {
    document.documentElement.lang = language;
    let current = true;
    void fetchHealth().then((answer) => {
      if (current) setHealth(answer);
    });
    return () => {
      current = false;
    };
  }, []);

  const text =
    health === undefined
      ? translate(language, "server.checking")
      : health === null
        ? translate(language, "server.down")
        : translate(language, "server.up", { version: health.version });

  return (
    <main className="start">
      <img src="/logo.svg" alt="" width={72} height={72} />
      <h1>Hangar Backup</h1>
      <p role="status" data-state={health === null ? "down" : "ok"}>
        {text}
      </p>
    </main>
  );
}
