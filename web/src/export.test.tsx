// Taking a backup along: the password goes to the server alone, and the lines open the file.

import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ExportDialog } from "./ExportDialog";
import { openLine } from "./exports";
import { RightsContext, rightsOf } from "./rights";
import { SnapshotPage } from "./SnapshotPage";
import {
  clear,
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
  history.replaceState(null, "", "/");
});
afterEach(() => {
  clear();
  vi.restoreAllMocks();
});

describe("the line that opens it", () => {
  it("goes to the downloads and into a folder beside the file", () => {
    expect(openLine("linux", "Office.hbexport")).toBe(
      `cd "$HOME/Downloads"\n'/usr/local/bin/hangar-backup-agent' open-export './Office.hbexport' .`,
    );
    expect(openLine("windows", "Office.hbexport")).toContain(`open-export '.\\Office.hbexport' .`);
  });

  it("runs nothing a name holds", () => {
    expect(openLine("macos", "a'; rm x #.hbexport")).toContain(`'./a'\\''; rm x #.hbexport'`);
    expect(openLine("windows", "a\u2019; x.hbexport")).toContain(`'.\\a\u2019\u2019; x.hbexport'`);
    expect(openLine("linux", "a\nb.hbexport").split("\n")).toHaveLength(2);
  });
});

describe("the dialog", () => {
  const PASSWORD = "a long password";
  const serveExports = (answer: () => Response) => {
    serve(({ path }) => (path === "/snapshots/7/exports" ? answer() : undefined));
  };
  const ordered = () => Response.json({ ticket: "once/1", name: "Old.hbexport" });
  const loaded: string[] = [];
  beforeEach(() => {
    loaded.length = 0;
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function click(
      this: HTMLAnchorElement,
    ) {
      loaded.push(this.getAttribute("href") ?? "");
    });
  });
  const fill = async (first: string, second: string) => {
    const [one, two] = document.querySelectorAll<HTMLInputElement>("dialog input");
    if (!one || !two) throw new Error("no fields");
    type(one, first);
    type(two, second);
    act(() => {
      document.querySelector<HTMLFormElement>("dialog form")?.requestSubmit();
    });
    await settle();
  };
  const dialog = <ExportDialog snapshot={7} path="C:/Users/me/Old" close={() => undefined} />;

  it("wants a password twice before it asks for anything", async () => {
    serveExports(ordered);
    await show(dialog);
    expect(shown()).toContain(text("export.lost"));
    await fill("short", "short");
    expect(shown()).toContain(text("password.short"));
    // The server counts bytes: 250 of these are one too many.
    const long = `${"\u{1f600}".repeat(250)}a`;
    await fill(long, long);
    expect(document.querySelector("dialog .field")?.textContent).toContain(
      text("error.password_length"),
    );
    await fill(PASSWORD, `${PASSWORD}!`);
    expect(shown()).toContain(text("password.differs"));
    expect(sent).toEqual([]);
  });

  it("loads the file once and says how to open it", async () => {
    serveExports(ordered);
    await show(dialog);
    await fill(PASSWORD, PASSWORD);
    expect(sent).toMatchObject([{ body: { path: "C:/Users/me/Old", password: PASSWORD } }]);
    expect(loaded).toEqual(["/api/v1/exports/once%2F1"]);
    expect(shown()).toContain(text("export.started", { name: "Old.hbexport" }));
    await click("macOS");
    expect(document.querySelector(".command")?.textContent).toBe(openLine("macos", "Old.hbexport"));
    expect(shown()).toContain(text("export.lost"));
    // Neither the password nor the ticket stays in the page.
    expect(document.body.innerHTML).not.toContain(PASSWORD);
    expect(document.body.innerHTML).not.toContain("once");
  });

  it("says why there is none and stays open", async () => {
    serveExports(() => problem(409, "image"));
    await show(dialog);
    await fill(PASSWORD, PASSWORD);
    expect(document.querySelector("dialog [role=alert]")?.textContent).toBe(text("error.image"));
    expect(loaded).toEqual([]);
  });
});

describe("the button in an open folder", () => {
  const FILE = {
    path: "C:/Users/me/Plan.pdf",
    name: "Plan.pdf",
    type: "file",
    size: 10,
    modified_ns: 0,
  };
  const page = <SnapshotPage id={7} path="C:/Users/me" />;
  beforeEach(() => {
    serve(({ path }) => {
      if (path === "/runs/7") return Response.json(RUN);
      if (path.startsWith("/runs?")) return Response.json([RUN]);
      if (path === "/devices") return Response.json([DEVICE]);
      return path.includes("/entries") ? Response.json({ entries: [FILE], next: null }) : undefined;
    });
  });

  it("is about this folder", async () => {
    await show(page);
    act(() => {
      document
        .querySelector<HTMLElement>(`[title="${text("export.of", { name: "me" })}"]`)
        ?.click();
    });
    await settle();
    expect(document.querySelector("dialog h2")?.textContent).toBe(
      text("export.of", { name: "me" }),
    );
  });

  it("closes its dialog when another backup is opened", async () => {
    serve(({ path }) => {
      const id = /^\/(?:runs|snapshots)\/(\d+)/.exec(path)?.[1];
      if (path === "/devices") return Response.json([DEVICE]);
      if (path.startsWith("/runs?")) return Response.json([{ ...RUN, id: 8 }, RUN]);
      if (path.includes("/entries")) return Response.json({ entries: [FILE], next: null });
      return id ? Response.json({ ...RUN, id: Number(id) }) : undefined;
    });
    // As the app does it: the same page with another backup, in the same folder.
    let go: (id: number) => void = () => undefined;
    function Page() {
      const [id, setId] = useState(7);
      go = setId;
      return <SnapshotPage id={id} path="C:/Users/me" />;
    }
    const start = `[title="${text("export.of", { name: "me" })}"]`;
    await show(<Page />);
    act(() => {
      document.querySelector<HTMLElement>(start)?.click();
    });
    const field = document.querySelector<HTMLInputElement>("dialog input");
    if (!field) throw new Error("no dialog");
    type(field, "a long password");
    act(() => {
      go(8);
    });
    await settle();
    await settle();
    expect(document.querySelector("dialog")).toBeNull();
    act(() => {
      document.querySelector<HTMLElement>(start)?.click();
    });
    expect(document.querySelector<HTMLInputElement>("dialog input")?.value).toBe("");
  });

  it("is the admin's", async () => {
    await show(<RightsContext value={rightsOf("member")}>{page}</RightsContext>);
    expect(shown()).toContain("Plan.pdf");
    expect(shown()).not.toContain(text("export"));
  });
});
