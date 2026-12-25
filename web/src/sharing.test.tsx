// Sharing a file by a link: making one, ending it, and the page of whoever has it.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { App } from "./App";
import { count, dateTime } from "./format";
import { RightsContext, rightsOf } from "./rights";
import { SharesCard } from "./Shares";
import { SHARED_DOWNLOAD } from "./sharing";
import { SnapshotPage } from "./SnapshotPage";
import {
  clear,
  keptHere,
  click,
  DEVICE,
  problem,
  RUN,
  sent,
  serve,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";

beforeEach(() => {
  localStorage.clear();
  history.replaceState(null, "", "/");
});
afterEach(() => {
  clear();
  vi.restoreAllMocks();
});

const TOKEN = "secret-of-the-link";
const EXPIRES = 1_800_000_000_000;
const button = (label: string) => {
  const all = [...document.querySelectorAll<HTMLButtonElement>("button")];
  return all.find((one) => (one.getAttribute("aria-label") ?? one.textContent) === label);
};
const press = async (label: string) => {
  const found = button(label);
  if (!found) throw new Error(`no button ${label}`);
  act(() => {
    found.click();
  });
  await settle();
};

describe("making a link", () => {
  const LABEL = text("share.of", { name: "Plan.pdf" });
  const serveBackup = (answer: () => Response) => {
    const file = { path: "C:/Users/me/Plan.pdf", name: "Plan.pdf", size: 10, modified_ns: 0 };
    const folder = { path: "C:/Users/me/Old", name: "Old", size: null, modified_ns: 0 };
    serve(({ path, method }) => {
      if (path === "/snapshots/7/shares" && method === "POST") return answer();
      if (path === "/runs/7") return Response.json(RUN);
      if (path.startsWith("/runs?")) return Response.json([RUN]);
      if (path === "/devices") return Response.json([DEVICE]);
      if (path.includes("/entries")) {
        const entries = [
          { ...folder, type: "directory" },
          { ...file, type: "file" },
        ];
        return Response.json({ entries, next: null });
      }
      return undefined;
    });
  };
  const made = () => Response.json({ id: 1, token: TOKEN, expires_ms: EXPIRES });
  const page = <SnapshotPage id={7} path="C:/Users/me" />;

  it("lasts a week unless told otherwise and shows the link once", async () => {
    serveBackup(made);
    await show(page);
    await press(LABEL);
    await click(text("share.create"));
    expect(sent).toMatchObject([
      {
        method: "POST",
        path: "/snapshots/7/shares",
        header: "1",
        body: { path: "C:/Users/me/Plan.pdf", valid_hours: 168, max_downloads: null },
      },
    ]);
    const link = `${location.origin}/share#${TOKEN}`;
    expect(document.querySelector("dialog .command")?.textContent).toBe(link);
    expect(shown()).toContain(text("share.until", { when: dateTime(EXPIRES) }));
    expect(shown()).toContain(text("share.reach"));
    expect(document.querySelector(`[aria-label="${text("share.qr")}"]`)).not.toBeNull();
    const copy = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    await press(text("copy"));
    expect(copy).toHaveBeenCalledWith(link);
    expect(shown()).toContain(text("copied"));
  });

  it("takes the days and the one download that were chosen", async () => {
    serveBackup(made);
    await show(page);
    await press(LABEL);
    await click(text("lock.days", { count: 30 }));
    await click(text("share.once"));
    await click(text("share.create"));
    expect(sent[0]?.body).toMatchObject({ valid_hours: 720, max_downloads: 1 });
    expect(shown()).toContain(text("share.once.hint"));
  });

  it("says why there is none and keeps the choice", async () => {
    serveBackup(() => problem(409, "too_many_shares"));
    await show(page);
    await press(LABEL);
    await click(text("share.create"));
    expect(document.querySelector('dialog [role="alert"]')?.textContent).toBe(
      text("error.too_many_shares"),
    );
    expect(button(text("share.create"))?.disabled).toBe(false);
  });

  it("also goes for a folder, which is a ZIP", async () => {
    serveBackup(made);
    await show(page);
    await press(text("share.of", { name: "Old" }));
    expect(shown()).toContain(text("share.text.folder"));
    await click(text("share.create"));
    expect(sent[0]?.body).toMatchObject({ path: "C:/Users/me/Old" });
    expect(sent[0]?.body).not.toHaveProperty("password");
  });

  it("has a password when that is wanted, and shows it once", async () => {
    serveBackup(made);
    await show(page);
    await press(LABEL);
    await click(text("share.password"));
    const input = document.querySelector<HTMLInputElement>("dialog .secret input");
    if (!input) throw new Error("no password");
    expect(input.value).toMatch(/^([a-km-z2-9]{4}-){3}[a-km-z2-9]{4}$/);
    const first = input.value;
    await press(text("share.password.suggest"));
    expect(input.value).not.toBe(first);
    type(input, "short");
    expect(button(text("share.create"))?.disabled).toBe(true);
    type(input, "long enough");
    await click(text("share.create"));
    expect(sent[0]?.body).toMatchObject({ password: "long enough" });
    expect(document.querySelector(".made-password .command")?.textContent).toBe("long enough");
    // The link does not tell it.
    expect(document.querySelector("dialog .command")?.textContent).not.toContain("long");
    expect(shown()).toContain(text("share.password.send"));
  });

  it("is for the admin", async () => {
    serveBackup(made);
    await show(<RightsContext value={rightsOf("member")}>{page}</RightsContext>);
    expect(shown()).toContain("Plan.pdf");
    expect(button(LABEL)).toBeUndefined();
    await click("Plan.pdf");
    expect(button(text("share"))).toBeUndefined();
  });

  it("also goes from the file that is looked at", async () => {
    serveBackup(made);
    await show(page);
    await click("Plan.pdf");
    await press(text("share"));
    expect(document.querySelectorAll("dialog")).toHaveLength(1);
    expect(shown()).toContain(LABEL);
  });
});

describe("the links that still work", () => {
  const SHARE = {
    id: 4,
    snapshot_id: 7,
    device_name: "Laptop",
    job_name: "Documents",
    path: "C:/Users/me/Plan.pdf",
    size: 10,
    folder: false,
    has_password: false,
    created_ms: EXPIRES - 1000,
    expires_ms: EXPIRES,
    downloads: 1,
    max_downloads: 3,
  };
  const serveShares = (ending: () => Response | undefined = () => undefined) => {
    let open = [SHARE];
    serve(({ path, method }) => {
      if (path === "/shares") return Response.json(open);
      if (method !== "DELETE") return undefined;
      open = [];
      return ending();
    });
  };

  it("say what they are to and how often they were used", async () => {
    serveShares();
    await show(<SharesCard />);
    expect(shown()).toContain("Plan.pdf");
    expect(shown()).toContain("Laptop, Documents");
    expect(shown()).toContain(text("shares.downloads.of", { count: count(1), all: count(3) }));
  });

  it("say which are folders and which have a password", async () => {
    const folder = { ...SHARE, path: "C:/Users/me/Old", folder: true, has_password: true };
    serve(({ path }) => (path === "/shares" ? Response.json([folder]) : undefined));
    await show(<SharesCard />);
    expect(shown()).toContain(text("shares.folder"));
    expect(shown()).toContain(text("shares.password"));
  });

  it.each([
    ["ended", undefined],
    ["over in the meantime", "not_found"],
  ])("are gone from the list once %s", async (_, code) => {
    serveShares(() => (code === undefined ? undefined : problem(404, code)));
    await show(<SharesCard />);
    await press(`${text("shares.end")}: Plan.pdf`);
    // Nothing ends before somebody says so.
    expect(sent).toEqual([]);
    const confirm = document.querySelector("dialog");
    expect(confirm?.textContent).toContain(text("shares.end.text"));
    await act(async () => {
      const all = [...(confirm?.querySelectorAll("button") ?? [])];
      all.find((one) => one.textContent === text("shares.end"))?.click();
      await Promise.resolve();
    });
    await settle();
    expect(sent).toMatchObject([{ method: "DELETE", path: "/shares/4", header: "1" }]);
    expect(shown()).toContain(text("shares.ended"));
    expect(shown()).toContain(text("shares.none"));
  });
});

describe("the page of a shared file", () => {
  const FILE = {
    name: "Plan.pdf",
    size: 2000,
    folder: false,
    expires_ms: EXPIRES,
    downloads_left: 1,
  };
  const requests: string[] = [];
  const serveShared = (answer: () => Response = () => Response.json(FILE)) => {
    requests.length = 0;
    serve(({ method, path }) => {
      requests.push(`${method} ${path}`);
      return path === "/share" ? answer() : undefined;
    });
  };
  const visit = async (token = TOKEN) => {
    history.replaceState(null, "", `/share#${token}`);
    await show(<App />);
  };

  it("asks for the link when there is no token, and asks the server nothing", async () => {
    serveShared();
    history.replaceState(null, "", "/share");
    await show(<App />);
    expect(shown()).toContain(text("shared.missing"));
    expect(requests).toEqual([]);
  });

  it("shows the file without a session and takes the token out of the address", async () => {
    serveShared();
    await visit();
    expect(location.href).not.toContain(TOKEN);
    expect(location.pathname).toBe("/share");
    // No question for a session, and the token only in the body.
    expect(requests).toEqual(["POST /share"]);
    expect(sent[0]?.body).toEqual({ token: TOKEN });
    expect(shown()).toContain("Plan.pdf");
    expect(shown()).toContain(text("share.until", { when: dateTime(EXPIRES) }));
    expect(shown()).toContain(text("shared.once"));
    expect(document.querySelector("nav")).toBeNull();
    for (const kept of [localStorage, sessionStorage]) {
      const values = Array.from({ length: kept.length }, (_, at) =>
        kept.getItem(kept.key(at) ?? ""),
      );
      expect(values.join(" ")).not.toContain(TOKEN);
    }
  });

  it("sends a real form once the server says the link still works", async () => {
    serveShared();
    await visit("another-link");
    const form = document.querySelector("form");
    expect(form?.getAttribute("action")).toBe(SHARED_DOWNLOAD);
    expect(form?.method).toBe("post");
    expect(form?.querySelector<HTMLInputElement>("[name=token]")?.value).toBe("another-link");
    const went: boolean[] = [];
    const watch = (event: Event) => {
      went.push(!event.defaultPrevented);
      event.preventDefault();
    };
    window.addEventListener("submit", watch);
    await click(text("download"));
    window.removeEventListener("submit", watch);
    // First held back to ask, then sent to the server.
    expect(went).toEqual([false, true]);
    expect(shown()).toContain(text("shared.started"));
  });

  it("says so when the link is over, also just before the download", async () => {
    let over = false;
    serveShared(() => (over ? problem(404, "share_gone") : Response.json(FILE)));
    await visit("a-third-link");
    over = true;
    const went = vi.fn((event: Event) => {
      expect(event.defaultPrevented).toBe(true);
    });
    window.addEventListener("submit", went);
    await click(text("download"));
    window.removeEventListener("submit", went);
    expect(went).toHaveBeenCalledTimes(1);
    expect(shown()).toContain(text("error.share_gone"));
    expect(shown()).not.toContain(text("shared.started"));
    clear();
    await visit("a-fourth-link");
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(text("error.share_gone"));
    expect(document.querySelector("form")).toBeNull();
  });

  describe("with a password", () => {
    const PASSWORD = "k7wm-3hqx";
    const guarded = (request: { password?: string }) =>
      request.password === PASSWORD
        ? Response.json({ ...FILE, name: "Old", folder: true })
        : problem(403, "share_password");
    const answerWith = (answer: (body: { password?: string }) => Response) => {
      serve(({ path, body }) =>
        path === "/share" && typeof body === "object" ? answer(body ?? {}) : undefined,
      );
    };
    const guess = async (password: string) => {
      const input = document.querySelector<HTMLInputElement>("input[type=password]");
      if (!input) throw new Error("no field");
      type(input, password);
      act(() => {
        document.querySelector("form")?.requestSubmit();
      });
      await settle();
    };

    it("tells nothing before it is right, and then sends it with the form", async () => {
      answerWith(guarded);
      await visit("guarded-1");
      expect(shown()).toContain(text("shared.password"));
      expect(shown()).not.toContain(text("error.wrong_password"));
      await guess("not this one");
      expect(document.querySelector("[role=alert]")?.textContent).toBe(
        text("error.wrong_password"),
      );
      expect(document.querySelector<HTMLInputElement>("input[type=password]")?.value).toBe("");
      expect(shown()).not.toContain("Old");
      await guess(PASSWORD);
      expect(shown()).toContain("Old");
      expect(document.querySelector<HTMLInputElement>("[name=password]")?.value).toBe(PASSWORD);
      expect(location.href).not.toContain(PASSWORD);
      expect(keptHere()).not.toContain(PASSWORD);
    });

    it("says so when too many guesses ended the link", async () => {
      let left = 1;
      answerWith((body) => {
        if (body.password !== undefined && left === 0) return problem(404, "share_gone");
        if (body.password !== undefined) left -= 1;
        return problem(403, "share_password");
      });
      await visit("guarded-2");
      await guess("one");
      await guess("two");
      expect(shown()).toContain(text("error.share_gone"));
      expect(document.querySelector("input")).toBeNull();
    });
  });
});
