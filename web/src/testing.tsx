// What the tests of pages share: a server that answers as told, and a page to look at.

import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { vi } from "vitest";

import { createBackend, type BackendOptions } from "../demo/backend.mjs";
import { parseErrorCode } from "./api";
import { forgetServerClock } from "./calendar";
import { forgetRuns } from "./live";
import { text } from "./text";

export interface Request {
  method: string;
  path: string;
  header: string | null;
  body: unknown;
}

type Answering = (request: Request) => Response | undefined;

let root: Root | undefined;

/** Everything that was sent to change something, oldest first. */
export const sent: Request[] = [];

/** Every request to the invented server with the status of its answer, oldest first. */
export const asked: { method: string; path: string; status: number }[] = [];

export const problem = (status: number, code: string) => Response.json({ code }, { status });

/** What stays of an answer to a HEAD: no body, the code of an error in a header. */
async function headOf(answer: Response): Promise<Response> {
  const { status, headers } = answer;
  if (!answer.ok && !headers.has("x-error-code")) {
    const body: unknown = await answer.json();
    headers.set("x-error-code", parseErrorCode(body));
  }
  return new Response(null, { status, headers });
}

const SIGNS_IN = ["/setup", "/login", "/join"];

/** Without an answer it is a 204 for a change and a 404 for a question. */
export function serve(answer: Answering) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  sent.length = 0;
  vi.stubGlobal("fetch", (address: string, init?: RequestInit) => {
    const body: unknown = typeof init?.body === "string" ? JSON.parse(init.body) : null;
    const request = {
      method: init?.method ?? "GET",
      path: address.replace("/api/v1", ""),
      header: new Headers(init?.headers).get("x-hangar-backup"),
      body,
    };
    // A ticket changes nothing, though it is asked for with a POST.
    const isTicket = request.path === "/tickets";
    const changes = request.method !== "GET" && request.method !== "HEAD" && !isTicket;
    if (changes) sent.push(request);
    const fallback = () => {
      if (isTicket) return Response.json({ ticket: "one" });
      if (SIGNS_IN.includes(request.path)) return Response.json({ secret: "of this tab" });
      return changes ? new Response(null, { status: 204 }) : problem(404, "not_found");
    };
    const answered = answer(request) ?? fallback();
    return request.method === "HEAD" ? headOf(answered) : Promise.resolve(answered);
  });
}

/** The invented server of the pictures and the demo: it knows every request and keeps changes. */
export function serveInvented(
  options: Partial<BackendOptions> = {},
  first: Answering = () => undefined,
) {
  const backend = createBackend({
    clock: () => Math.floor(Date.now() / 1000),
    offsetMinutes: -new Date().getTimezoneOffset(),
    version: "0.2.0",
    ...options,
  });
  asked.length = 0;
  serve((request) => {
    const own = first(request);
    if (own) return own;
    const address = new URL(`/api/v1${request.path}`, "http://localhost");
    const answered = backend.answer(request.method, address, request.body);
    if (!answered) throw new Error(`not invented: ${request.method} ${request.path}`);
    asked.push({ method: request.method, path: request.path, status: answered.status });
    if (answered.headers) return new Response(null, answered);
    if (answered.file) {
      const { type, text = "" } = answered.file;
      return new Response(text, { headers: { "content-type": type } });
    }
    return answered.body === undefined || answered.body === null
      ? new Response(null, { status: 204 })
      : Response.json(answered.body, { status: answered.status });
  });
}

export const settle = () =>
  act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 5));
  });

export async function show(page: ReactNode) {
  const container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  act(() => {
    root?.render(page);
  });
  await settle();
}

export function clear() {
  forgetServerClock();
  forgetRuns();
  act(() => {
    root?.unmount();
  });
  document.body.innerHTML = "";
}

/** Everything this browser keeps of the page. */
export const keptHere = () =>
  [localStorage, sessionStorage]
    .flatMap((kept) =>
      Array.from({ length: kept.length }, (_, at) => kept.getItem(kept.key(at) ?? "")),
    )
    .join(" ");

export const shown = () => document.body.textContent;

export async function click(label: string) {
  const all = [...document.querySelectorAll<HTMLElement>("button, a, label")];
  const found = all.find((element) => element.textContent.startsWith(label));
  if (!found) throw new Error(`nothing to click: ${label}`);
  act(() => {
    found.click();
  });
  await settle();
}

/** Ticks the box before a file or a folder. */
export async function pick(name: string) {
  const boxes = [...document.querySelectorAll<HTMLInputElement>(".pick input")];
  const box = boxes.find((one) => one.getAttribute("aria-label") === text("choose", { name }));
  if (!box) throw new Error(`nothing to pick: ${name}`);
  act(() => {
    box.click();
  });
  await settle();
}

export function type(input: HTMLInputElement, value: string) {
  act(() => {
    // Past React's own setter, which would hide the change from it.
    Reflect.set(HTMLInputElement.prototype, "value", value, input);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export const DEVICE = {
  id: 1,
  name: "Laptop",
  platform: "windows",
  os_version: "Windows 11",
  agent_version: "0.1.0",
  enrolled_at: 1_700_000_000,
  last_seen_at: 1_700_000_000,
  online: true,
};

export const EMPTY_OVERVIEW = {
  snapshots: 0,
  source_bytes: 0,
  stored_bytes: null,
  free_bytes: null,
  sweep_blocked: null,
  retention_held: false,
  waiting: [],
  running: [],
  latest: [],
  history: [],
};

export const RUN = {
  id: 7,
  job_id: 3,
  job_name: "Documents",
  device_id: 1,
  device_name: "Laptop",
  kind: "full",
  trigger: "manual",
  state: "warnings",
  started_at: 1_700_000_000,
  finished_at: 1_700_000_060,
  stats: {
    files: 2,
    folders: 1,
    bytes: 2000,
    files_read: 2,
    bytes_read: 2000,
    bytes_uploaded: 900,
    files_skipped: 3,
  },
  current_path: null,
  message: null,
  restorable: true,
  warnings: [{ path: "C:/Users/me/open.pst", message: "in use" }],
};
