// The emergency drill, quiet gaps, and the news of a newer server.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { fetchOverview, RUNS_PER_PAGE } from "./api";
import { App } from "./App";
import { Concerns } from "./Concerns";
import { DrillCard } from "./DrillCard";
import { DrillPage } from "./DrillPage";
import { count } from "./format";
import type { Everything } from "./Overview";
import { RightsContext, rightsOf } from "./rights";
import { ServerUpdateCard, ServerUpdateHint } from "./ServerUpdateCard";
import { UPDATE_COMMANDS } from "./serverUpdate";
import {
  clear,
  click,
  EMPTY_OVERVIEW,
  problem,
  RUN,
  sent,
  serve,
  serveInvented,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { text } from "./text";
import { NO_DAMAGE } from "./watch";

const KEY = "7qxm 4ktb 9hrc 2wnp 6vjd 8flg 3yas 5euz";
const DAY = 86_400;
const now = () => Math.floor(Date.now() / 1000);

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  history.replaceState(null, "", "/");
});
afterEach(() => {
  clear();
  vi.restoreAllMocks();
});

const button = (label: string) =>
  [...document.querySelectorAll("button")].find((one) => one.textContent === label);

describe("the emergency drill", () => {
  const input = () => {
    const found = document.querySelector<HTMLInputElement>("main input, input");
    if (!found) throw new Error("no field for the key");
    return found;
  };
  const tryKey = async (key: string) => {
    type(input(), key);
    act(() => {
      document.querySelector("form")?.requestSubmit();
    });
    await settle();
  };

  it("leads through all five steps", async () => {
    serveInvented({ drill: { last_at: null } });
    await show(<DrillPage />);
    expect(shown()).toContain(text("protect.count", { done: count(0), all: count(5) }));
    await tryKey(KEY);
    // Sent once, and forgotten here.
    expect(sent).toMatchObject([{ path: "/drill/key", body: { recovery_key: KEY } }]);
    expect(document.querySelector("form")).toBeNull();
    // The next step has the focus, not nothing.
    expect(document.activeElement?.textContent).toBe(text("drill.copy"));
    await click(text("drill.copy.done"));
    await click(text("drill.restore.done"));
    await click(text("drill.stick.skip"));
    expect(shown()).toContain(text("protect.count", { done: count(4), all: count(5) }));
    // What was passed over is not said to be there.
    const said = [...document.querySelectorAll(".drill-step h2 small")].map(
      (one) => one.textContent,
    );
    const done = text("protect.done");
    expect(said).toEqual([done, done, done, text("drill.skipped")]);
    await click(text("drill.sheet.done"));
    expect(sent.slice(1).map(({ body }) => body)).toEqual([
      { step: "copy", skipped: false },
      { step: "restore", skipped: false },
      { step: "stick", skipped: true },
      { step: "sheet", skipped: false },
    ]);
    expect(document.activeElement?.textContent).toBe(text("drill.finished"));
  });

  it("says that the key is wrong and where the right one is", async () => {
    serveInvented({ drill: { last_at: null } });
    await show(<DrillPage />);
    await tryKey("WRONG");
    expect(document.querySelector("form [role=alert]")?.textContent).toContain(
      text("error.wrong_key"),
    );
    expect(document.querySelector("form [role=alert] a")?.getAttribute("href")).toContain(
      "/settings/safe",
    );
    expect(location.href).not.toContain("WRONG");
  });

  it("does not take a step for done that the server does not find", async () => {
    serveInvented({ drill: { last_at: null, done: ["key"] } }, ({ path }) =>
      path === "/drill/steps" ? problem(409, "drill") : undefined,
    );
    await show(<DrillPage />);
    await click(text("drill.copy.done"));
    expect(shown()).toContain(text("drill.copy.missing"));
    expect(shown()).toContain(text("protect.count", { done: count(1), all: count(5) }));
  });

  it("lets nobody pass over the key and the sheet", async () => {
    serveInvented({ drill: { last_at: null, done: ["copy", "restore", "stick"] } });
    await show(<DrillPage />);
    expect(button(text("drill.key.submit"))).toBeDefined();
    expect(document.querySelectorAll(".drill-body button")).toHaveLength(1);
    await click(text("drill.sheet"));
    expect(document.querySelectorAll(".drill-body button")).toHaveLength(1);
  });

  it("rests until the next one is due, and can be done again", async () => {
    serveInvented();
    await show(<DrillPage />);
    expect(shown()).toContain(text("drill.good"));
    await click(text("drill.again"));
    expect(button(text("drill.key.submit"))).toBeDefined();
  });

  it("starts by itself when it is due", async () => {
    serveInvented({ drill: { last_at: now() - 200 * DAY } });
    await show(<DrillPage />);
    expect(shown()).not.toContain(text("drill.good"));
    expect(button(text("drill.key.submit"))).toBeDefined();
  });

  it("reminds as often as somebody likes, also never", async () => {
    serveInvented();
    await show(<DrillCard />);
    const choice = document.querySelector("select");
    if (!choice) throw new Error("nothing to choose from");
    const pick = async (value: string) => {
      act(() => {
        choice.value = value;
        choice.dispatchEvent(new Event("change", { bubbles: true }));
      });
      await settle();
    };
    expect(choice.value).toBe("180");
    await pick("90");
    await pick("");
    expect(sent.map(({ body }) => body)).toEqual([{ every_days: 90 }, { every_days: null }]);
  });

  it("is a point of the protection check", async () => {
    serveInvented({ drill: { last_at: null } });
    await show(<App />);
    expect(document.querySelector('a[href="/drill"]')).not.toBeNull();
    clear();
    // A server from before knows nothing of it.
    serveInvented({}, ({ path }) => (path === "/drill" ? problem(404, "not_found") : undefined));
    await show(<App />);
    expect(shown()).not.toContain(text("drill"));
  });
});

describe("a quiet gap", () => {
  it("leads to the last backup that has the files, and can be fine", async () => {
    serveInvented({ concerns: true });
    await show(<App />);
    expect(shown()).toContain(text("concern.folder_empty"));
    expect(shown()).toContain("C:\\Users\\Family\\Scans");
    const link = [...document.querySelectorAll("a")].find(
      (one) => one.textContent === text("concern.open"),
    );
    expect(link?.getAttribute("href")).toMatch(
      /^\/backups\/\d+\?path=C%3A%2FUsers%2FFamily%2FScans$/,
    );
    await click(text("concern.open"));
    expect(shown()).toContain("Insurance.pdf");
    history.back();
    await settle();
    await settle();
    await click(text("concern.dismiss"));
    expect(sent.at(-1)?.path).toBe("/concerns/1/dismiss");
    expect(shown()).not.toContain(text("concern.folder_empty"));
  });

  describe("of a folder whose last files are older than what the overview knows", () => {
    const at = now() - 5 * DAY;
    const run = (id: number, startedAt: number, restorable = true) => ({
      ...RUN,
      id,
      started_at: startedAt,
      restorable,
    });
    /** Its newest backups are empty; `older` is what the history says from before. */
    const showGap = async (older: (before: number) => Response) => {
      serve(({ path }) => {
        const { pathname, searchParams } = new URL(path, "http://localhost");
        if (pathname === "/runs") {
          expect(searchParams.get("job_id")).toBe("3");
          return older(Number(searchParams.get("before")));
        }
        return pathname === "/overview"
          ? Response.json({
              ...EMPTY_OVERVIEW,
              latest: [run(901, now() - DAY)],
              history: [
                { ...run(900, at), files_skipped: 0 },
                { ...run(901, now() - DAY), files_skipped: 0 },
              ],
              concerns: [{ id: 1, job_id: 3, at, what: "folder_empty", path: "C:/Scans" }],
            })
          : undefined;
      });
      const overview = await fetchOverview();
      if (!overview.ok) throw new Error(overview.error);
      const all: Everything = {
        devices: [],
        jobs: [],
        overview: overview.value,
        damage: NO_DAMAGE,
        untrusted: new Set(),
        nowMs: Date.now(),
      };
      await show(<Concerns all={all} reload={() => Promise.resolve()} />);
      await settle();
      expect(shown()).toContain(text("concern.folder_empty"));
      return document.querySelector(".alarm a.button")?.getAttribute("href");
    };

    it("looks for it in the history, page by page", async () => {
      const found = await showGap((before) => {
        const gone = Array.from({ length: RUNS_PER_PAGE }, (_, index) =>
          run(899 - index, at - (index + 1) * DAY, false),
        );
        return Response.json(before === 900 ? gone : [run(42, at - 90 * DAY)]);
      });
      expect(found).toBe("/backups/42?path=C%3A%2FScans");
    });

    it("offers none when there is none any more, or nobody knows", async () => {
      expect(await showGap(() => Response.json([run(42, at - 90 * DAY, false)]))).toBeUndefined();
      clear();
      expect(await showGap(() => problem(500, "internal"))).toBeUndefined();
    });
  });

  it("is not the member's to settle", async () => {
    serveInvented({ concerns: true, members: true, as: "Mara" });
    await show(<App />);
    expect(shown()).not.toContain(text("concern.dismiss"));
  });
});

describe("a newer server", () => {
  const hint = <ServerUpdateHint folded={false} />;

  it("is looked for only once somebody turned it on", async () => {
    serveInvented({ newer: null });
    await show(<ServerUpdateCard />);
    expect(shown()).toContain(text("server_update.look.hint"));
    expect(shown()).not.toContain(text("server_update.none"));
    await click(text("server_update.look"));
    expect(sent).toMatchObject([{ method: "PUT", path: "/server-update", body: { looks: true } }]);
    expect(shown()).toContain(text("server_update.none"));
  });

  it("comes with the lines to copy and a warning", async () => {
    serveInvented({ newer: "0.5.0-1200" });
    await show(<ServerUpdateCard />);
    const lines = [...document.querySelectorAll(".command")].map((one) => one.textContent);
    expect(lines).toEqual(["HANGAR_BACKUP_VERSION=0.5.0", UPDATE_COMMANDS]);
    expect(shown()).toContain(text("server_update.newer", { version: "0.5.0-1200" }));
    expect(shown()).toContain(text("server_update.before"));
    expect(document.querySelector("a")?.href).toBe(
      "https://github.com/feoren/hangar-backup/releases/tag/v0.5.0",
    );
  });

  it("is in the menu for the admin alone", async () => {
    serveInvented({ newer: "0.5.0-1200" });
    await show(hint);
    expect(shown()).toContain(text("server_update.hint", { version: "0.5.0-1200" }));
    clear();
    await show(<RightsContext value={rightsOf("member")}>{hint}</RightsContext>);
    expect(shown()).toBe("");
  });

  it("is shown without a build that nobody knows", async () => {
    serveInvented({ newer: "0.5.0" });
    await show(<ServerUpdateCard />);
    expect(shown()).toContain(text("server_update.newer", { version: "0.5.0" }));
  });

  it("is not denied while the first answer is still to come", async () => {
    const news = { looks: true, checked_at: null, failed: false, newer: null, build: null };
    serve(() => Response.json(news));
    await show(<ServerUpdateCard />);
    expect(shown()).toContain(text("server_update.looking"));
    expect(shown()).not.toContain(text("server_update.none"));
  });

  it("never puts into a line what is no version", async () => {
    const news = { looks: true, checked_at: now(), failed: false, newer: "1; rm -rf ~" };
    serve(({ path }) => (path === "/server-update" ? Response.json(news) : undefined));
    await show(<ServerUpdateCard />);
    expect(shown()).not.toContain("rm -rf");
    expect(document.querySelector(".command")).toBeNull();
  });

  it("says that the last look failed, and is gone with a server that knows nothing of it", async () => {
    const news = { looks: true, checked_at: now(), failed: true, newer: null };
    serve(() => Response.json(news));
    await show(<ServerUpdateCard />);
    expect(shown()).toContain(text("server_update.failed"));
    clear();
    serve(() => undefined);
    await show(<ServerUpdateCard />);
    expect(shown()).toBe("");
  });
});
