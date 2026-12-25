import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { version } from "../package.json";
import { App } from "../src/App";
import { setWay } from "../src/router";
import "../src/styles.css";
import "../src/views.css";
import { describePage, language } from "../src/text";
import "./demo.css";
import { NOTE } from "./note";
import { installServer } from "./server";

// A release writes X.Y.Z+Build there; shown is X.Y.Z-Build, as the real server says it.
installServer(version.replace("+", "-"));
// No server answers the addresses of the pages here, so they stand behind the "#".
setWay({ read: () => location.hash.slice(1) || "/", show: (address) => `#${address}` });

describePage();

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <p className="demo-note">
        <strong>Demo</strong> {NOTE[language]}
      </p>
      <App />
    </StrictMode>,
  );
}
