// Serves the built web interface (web/dist), the status window of the icon beside the clock
// (tray/src/window, below /tray/) and the answers of an invented server, on 127.0.0.1 only.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";

import { createBackend } from "../../web/demo/backend.mjs";
import { NOW } from "../../web/demo/data.mjs";

const TYPES = {
  ".css": "text/css; charset=utf-8",
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".txt": "text/plain; charset=utf-8",
  ".webmanifest": "application/manifest+json",
};

/** Every file below `folder` by its address below `prefix`. Nothing else can be asked for. */
function filesBelow(folder, prefix) {
  return readdirSync(folder, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => {
      const file = path.join(entry.parentPath, entry.name);
      return [`${prefix}${path.relative(folder, file).replaceAll("\\", "/")}`, file];
    });
}

const NOT_FOUND = { status: 404, body: { code: "not_found" } };

async function readJson(request) {
  const parts = [];
  for await (const part of request) parts.push(part);
  return parts.length === 0 ? null : JSON.parse(Buffer.concat(parts).toString("utf8"));
}

/**
 * Starts the server on a free port. `unknown` collects requests nothing answers: a scene with one
 * shows an error message instead of what it should. `state` is what the invented server starts with
 * (createBackend): without `alarms` no backup looks wrong, without `members` there is only the admin.
 */
export async function startServer(repo, version, state = {}) {
  const dist = path.join(repo, "web/dist");
  if (!existsSync(path.join(dist, "index.html"))) {
    throw new Error("web/dist is missing. Build the web interface first: cd web && pnpm build");
  }
  const files = new Map([
    ...filesBelow(dist, "/"),
    ...filesBelow(path.join(repo, "tray/src/window"), "/tray/"),
    ["/tray/logo.svg", path.join(repo, "web/public/logo.svg")],
  ]);
  const backend = createBackend({ clock: () => NOW, version, ...state });
  const unknown = [];
  const handle = async (request, response) => {
    // The pages take the time from here.
    response.setHeader("date", new Date(NOW * 1000).toUTCString());
    response.setHeader("cache-control", "no-store");
    const address = new URL(request.url, "http://127.0.0.1");
    if (address.pathname.startsWith("/api/")) {
      const known = backend.answer(request.method, address, await readJson(request));
      if (!known) unknown.push(`${request.method} ${address.pathname}`);
      const { status, body, headers } = known ?? NOT_FOUND;
      response.writeHead(status, { "content-type": "application/json", ...headers });
      response.end(headers ? undefined : JSON.stringify(body));
      return;
    }
    // Every address without a file is a page of the web interface, as on the real server.
    const file = files.get(address.pathname) ?? files.get("/index.html");
    response.writeHead(200, {
      "content-type": TYPES[path.extname(file)] ?? "application/octet-stream",
    });
    response.end(readFileSync(file));
  };
  const server = createServer((request, response) => {
    handle(request, response).catch((error) => {
      unknown.push(`${request.method} ${request.url}: ${String(error)}`);
      response.writeHead(500).end();
    });
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    unknown,
    close() {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}
