// Serves the built web interface (web/dist), the status window of the icon beside the clock
// (tray/src/window, below /tray/) and the answers of an invented server, on 127.0.0.1 only.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import path from "node:path";

import * as data from "./data.mjs";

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
const found = (body) => (body ? { status: 200, body } : NOT_FOUND);

/** The answer to a request of the web interface, or `undefined` for one no scene should make. */
function answer(method, address, body, version) {
  const { pathname, searchParams: query } = address;
  const route = `${method} ${pathname.replace("/api/v1", "").replace(/\/\d+/g, "/#")}`;
  const id = Number(/\/(\d+)/.exec(pathname.replace("/api/v1", ""))?.[1]);
  switch (route) {
    case "GET /session":
      return found({
        state: "signed_in",
        server_version: version,
        recovery_key_saved: true,
      });
    case "GET /devices":
      return found(data.devices);
    case "GET /jobs":
      return found(data.jobs);
    case "GET /overview":
      return found(data.overview);
    case "GET /statistics":
      return found(data.statistics(Number(query.get("days")), Number(query.get("offset_minutes"))));
    case "GET /restores":
      return found(data.restores);
    case "GET /runs": {
      const [job, before] = [query.get("job_id"), query.get("before")];
      return found(
        data.runs
          .filter((run) => job === null || run.job_id === Number(job))
          .filter((run) => before === null || run.id < Number(before))
          .slice(0, Number(query.get("limit"))),
      );
    }
    case "GET /runs/#":
      return found(data.runs.find((run) => run.id === id));
    case "GET /snapshots/#/entries":
      return found(id === data.OPENED ? data.snapshotFolder(query.get("path")) : null);
    case "POST /devices/#/browse":
      return found(data.browse(body.path));
    case "POST /enrollments":
      return found(data.enrollment);
    case "GET /downloads":
      return found(data.downloads);
    default:
      return undefined;
  }
}

async function readJson(request) {
  const parts = [];
  for await (const part of request) parts.push(part);
  return parts.length === 0 ? null : JSON.parse(Buffer.concat(parts).toString("utf8"));
}

/**
 * Starts the server on a free port. `unknown` collects requests nothing answers: a scene with one
 * shows an error message instead of what it should.
 */
export async function startServer(repo, version) {
  const dist = path.join(repo, "web/dist");
  if (!existsSync(path.join(dist, "index.html"))) {
    throw new Error("web/dist is missing. Build the web interface first: cd web && pnpm build");
  }
  const files = new Map([
    ...filesBelow(dist, "/"),
    ...filesBelow(path.join(repo, "tray/src/window"), "/tray/"),
    ["/tray/logo.svg", path.join(repo, "web/public/logo.svg")],
  ]);
  const unknown = [];
  const handle = async (request, response) => {
    // The pages take the time from here.
    response.setHeader("date", new Date(data.NOW * 1000).toUTCString());
    response.setHeader("cache-control", "no-store");
    const address = new URL(request.url, "http://127.0.0.1");
    if (address.pathname.startsWith("/api/")) {
      const known = answer(request.method, address, await readJson(request), version);
      if (!known) unknown.push(`${request.method} ${address.pathname}`);
      const { status, body } = known ?? NOT_FOUND;
      response.writeHead(status, { "content-type": "application/json" });
      response.end(JSON.stringify(body));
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
