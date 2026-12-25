// The small pictures of a folder, and the switch between names and tiles.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { SnapshotPage } from "./SnapshotPage";
import { clear, click, DEVICE, pick, RUN, serve, settle, show, shown } from "./testing";
import { text } from "./text";
import { isPicture, isSmallEnough, Thumbs, type Drawn } from "./thumbs";

const picture = () => document.createElement("canvas");

describe("small pictures", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  /** Pictures that are drawn when told to. */
  function held() {
    const running = new Map<string, (drawn: Drawn) => void>();
    const drawn: string[] = [];
    const thumbs = new Thumbs((_, path) => {
      drawn.push(path);
      return new Promise((resolve) => running.set(path, resolve));
    });
    const finish = async (path: string, result: Drawn) => {
      running.get(path)?.(result);
      running.delete(path);
      await vi.advanceTimersByTimeAsync(0);
    };
    return { thumbs, running, drawn, finish };
  }

  it("come three at a time", async () => {
    const { thumbs, running, finish } = held();
    const show = vi.fn();
    for (const path of ["a", "b", "c", "d", "e"]) thumbs.want(1, path, show);
    expect([...running.keys()]).toEqual(["a", "b", "c"]);
    await finish("b", picture());
    expect([...running.keys()]).toEqual(["a", "c", "d"]);
    expect(show).toHaveBeenCalledTimes(1);
  });

  it("are drawn once and kept", async () => {
    const { thumbs, drawn, finish } = held();
    const small = picture();
    const [one, two, later] = [vi.fn(), vi.fn(), vi.fn()];
    thumbs.want(1, "a", one);
    thumbs.want(1, "a", two);
    await finish("a", small);
    thumbs.want(1, "a", later);
    for (const show of [one, two, later]) expect(show).toHaveBeenCalledWith(small);
    expect(drawn).toEqual(["a"]);
    // The same name in another backup is another file.
    thumbs.want(2, "a", later);
    expect(drawn).toEqual(["a", "a"]);
  });

  it("are not asked for once out of view", async () => {
    const { thumbs, drawn, finish } = held();
    const show = vi.fn();
    const back = ["a", "b", "c", "d"].map((path) => thumbs.want(1, path, show));
    back[3]?.();
    back[0]?.();
    await finish("a", picture());
    expect(drawn).toEqual(["a", "b", "c"]);
    expect(show).not.toHaveBeenCalled();
  });

  it("are asked for again when the server had no room, not for ever", async () => {
    const { thumbs, drawn, finish } = held();
    const show = vi.fn();
    thumbs.want(1, "a", show);
    for (let round = 0; round < 6; round += 1) {
      await finish("a", "later");
      await vi.advanceTimersByTimeAsync(4000);
      expect(drawn).toHaveLength(Math.min(round + 1, 4));
      await vi.advanceTimersByTimeAsync(2000);
    }
    expect(drawn).toHaveLength(4);
    // Coming into view again is a new try.
    thumbs.want(1, "a", show);
    await finish("a", picture());
    expect(show).toHaveBeenCalledTimes(1);
  });

  it("make room for others while they wait", async () => {
    const { thumbs, running, finish } = held();
    for (const path of ["a", "b", "c", "d"]) thumbs.want(1, path, vi.fn());
    await finish("a", "later");
    expect([...running.keys()]).toEqual(["b", "c", "d"]);
  });

  it("stay away where there is nothing to draw", async () => {
    const { thumbs, drawn, finish } = held();
    thumbs.want(1, "a", vi.fn());
    await finish("a", "none");
    thumbs.want(1, "a", vi.fn());
    expect(drawn).toEqual(["a"]);
    thumbs.want(1, "b", vi.fn());
    await finish("b", "broken");
    await vi.advanceTimersByTimeAsync(6000);
    await finish("b", "broken");
    thumbs.want(1, "b", vi.fn());
    await vi.advanceTimersByTimeAsync(6000);
    expect(drawn).toEqual(["a", "b", "b"]);
  });

  it("are for pictures a browser can show, up to 15 MiB", () => {
    const file = (path: string) => isPicture({ type: "file", path });
    expect(["C:/a.JPG", "C:/a.jpeg", "a.webp", "a.png"].every(file)).toBe(true);
    expect(["C:/a.jpg/b", "a.svg", "a.pdf", "jpg", "a.heic"].some(file)).toBe(false);
    expect(isPicture({ type: "directory", path: "C:/a.jpg" })).toBe(false);
    expect([0, 15 * 1024 * 1024].every(isSmallEnough)).toBe(true);
    expect([15 * 1024 * 1024 + 1, null].some(isSmallEnough)).toBe(false);
  });
});

describe("a folder with pictures", () => {
  beforeEach(() => {
    localStorage.clear();
    history.replaceState(null, "", "/");
    // Nothing is in view until a test says so.
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        seen: IntersectionObserverCallback;
        constructor(seen: IntersectionObserverCallback) {
          this.seen = seen;
          watching.push(this);
        }
        observe() {
          this.watched = true;
        }
        watched = false;
        disconnect() {
          this.watched = false;
        }
      },
    );
    watching.length = 0;
    previews.length = 0;
  });
  afterEach(() => {
    clear();
    vi.unstubAllGlobals();
  });

  const watching: { seen: IntersectionObserverCallback; watched: boolean }[] = [];
  const previews: string[] = [];
  const entry = (name: string, size: number) => ({
    path: `C:/Users/me/${name}`,
    name,
    type: "file",
    size,
    modified_ns: 0,
  });
  const serveFolder = (...entries: object[]) => {
    serve(({ path }) => {
      if (path === "/runs/7") return Response.json(RUN);
      if (path.startsWith("/runs?")) return Response.json([RUN]);
      if (path === "/devices") return Response.json([DEVICE]);
      if (path.includes("/entries")) return Response.json({ entries, next: null });
      if (path.includes("/preview")) {
        previews.push(path);
        return new Response("words", { headers: { "content-type": "text/plain" } });
      }
      return undefined;
    });
  };
  const page = <SnapshotPage id={7} path="C:/Users/me" />;
  const tiles = () => document.querySelectorAll(".file-tile").length;

  it("offers tiles and remembers them", async () => {
    serveFolder(entry("a.jpg", 10), entry("b.txt", 10));
    await show(page);
    expect(tiles()).toBe(0);
    await click(text("files.tiles"));
    expect(tiles()).toBe(2);
    clear();
    await show(page);
    expect(tiles()).toBe(2);
    await click(text("files.list"));
    expect(tiles()).toBe(0);
  });

  it("offers none without a picture, also when they were chosen elsewhere", async () => {
    localStorage.setItem("hangar-backup-files", "tiles");
    serveFolder(entry("b.txt", 10));
    await show(page);
    expect(shown()).not.toContain(text("files.tiles"));
    expect(tiles()).toBe(0);
  });

  it("asks only for the pictures in view that are not too large", async () => {
    localStorage.setItem("hangar-backup-files", "tiles");
    serveFolder(entry("a.jpg", 10), entry("b.jpg", 10), entry("c.jpg", 20e6), entry("d.txt", 1));
    await show(page);
    // The large one and the text have just their sign.
    const pictures = watching.filter(({ watched }) => watched);
    expect(pictures).toHaveLength(2);
    expect(previews).toEqual([]);
    act(() => {
      const inView: Partial<IntersectionObserverEntry>[] = [{ isIntersecting: true }];
      Reflect.apply(pictures[1]?.seen ?? (() => undefined), null, [inView]);
    });
    await settle();
    expect(previews).toHaveLength(1);
    expect(decodeURIComponent(previews[0] ?? "")).toContain("b.jpg");
  });

  it("chooses, shows and saves as in the list", async () => {
    localStorage.setItem("hangar-backup-files", "tiles");
    serveFolder(entry("a.jpg", 10));
    await show(page);
    await pick("a.jpg");
    expect(shown()).toContain(text("browse.chosen", { count: "1" }));
    expect(document.querySelector(".file-tile a[download]")).not.toBeNull();
    await click("a.jpg");
    expect(document.querySelector("dialog .preview")).not.toBeNull();
  });
});
