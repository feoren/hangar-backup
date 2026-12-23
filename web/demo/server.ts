import { createBackend } from "./backend.mjs";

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
    return new Response(JSON.stringify(answered?.body ?? { code: "not_found" }), {
      status: answered?.status ?? 404,
      headers,
    });
  };

  // A file of a backup is a plain link to the server; here it saves a few invented words.
  document.addEventListener(
    "click",
    (event) => {
      const link = event.target instanceof Element ? event.target.closest("a") : null;
      if (!link?.getAttribute("href")?.startsWith(API)) return;
      event.preventDefault();
      const address = URL.createObjectURL(new Blob(["Hangar Backup, Demo\n"]));
      const save = document.createElement("a");
      save.href = address;
      save.download = `${link.download || "Demo"}.txt`;
      save.click();
      setTimeout(() => {
        URL.revokeObjectURL(address);
      }, 1000);
    },
    true,
  );
}
