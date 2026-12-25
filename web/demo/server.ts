import { setPreviewSource } from "../src/ease";
import { createBackend } from "./backend.mjs";
import day from "./samples/day.webp";
import paper from "./samples/document.pdf?url";
import evening from "./samples/evening.webp";

const API = "/api/v1/";

/** Answers the requests of the interface in the page itself; nothing goes to a network. */
export function installServer(version: string) {
  const clock = () => Date.now() / 1000;
  const offsetMinutes = -new Date().getTimezoneOffset();
  const backend = createBackend({
    clock: () => Math.floor(clock()),
    offsetMinutes,
    version,
    alarms: true,
    concerns: true,
    newer: "0.4.1-1200",
    members: true,
    lockDays: 3,
    disks: true,
    groups: true,
  });

  // Without a server there is no address for a picture of a backup: these stand in for all.
  // One and the same is another one in every other backup, so there is something to compare.
  setPreviewSource((snapshot, path) => {
    const isDay = (path.length + snapshot) % 2 === 0;
    const value = path.endsWith(".pdf") ? paper : isDay ? day : evening;
    return Promise.resolve({ ok: true, value });
  });

  globalThis.fetch = async (input, init) => {
    // A moment, so that waiting looks as it does with a server.
    await new Promise((resolve) => setTimeout(resolve, 90));
    const address = new URL(input instanceof Request ? input.url : input, "http://demo.invalid");
    const headers = { date: new Date().toUTCString(), "content-type": "application/json" };
    if (address.pathname.startsWith(`${API}installers/`)) {
      return new Response(new Blob(["Demo"]), { headers });
    }
    const sent: unknown = typeof init?.body === "string" ? JSON.parse(init.body) : null;
    const answered = backend.answer(init?.method ?? "GET", address, sent);
    if (answered?.headers) return new Response(null, answered);
    if (answered?.file) {
      const { type, text = "" } = answered.file;
      return new Response(text, { headers: { "content-type": type } });
    }
    return new Response(JSON.stringify(answered?.body ?? { code: "not_found" }), {
      status: answered?.status ?? 404,
      headers,
    });
  };

  // The form on the page of a shared file: the same few invented words, and one download less.
  document.addEventListener(
    "submit",
    (event) => {
      const form = event.target;
      if (!(form instanceof HTMLFormElement)) return;
      if (event.defaultPrevented || !form.getAttribute("action")?.startsWith(API)) return;
      event.preventDefault();
      const address = new URL(form.action);
      backend.answer("POST", address, Object.fromEntries(new FormData(form)));
      saveWords("Demo");
    },
    false,
  );

  // A file of a backup is a plain link to the server; here it saves a few invented words.
  document.addEventListener(
    "click",
    (event) => {
      const link = event.target instanceof Element ? event.target.closest("a") : null;
      if (!link?.getAttribute("href")?.startsWith(API)) return;
      event.preventDefault();
      saveWords(link.download || "Demo");
    },
    true,
  );
}

function saveWords(name: string) {
  const address = URL.createObjectURL(new Blob(["Hangar Backup, Demo\n"]));
  const save = document.createElement("a");
  save.href = address;
  save.download = `${name}.txt`;
  save.click();
  setTimeout(() => {
    URL.revokeObjectURL(address);
  }, 1000);
}
