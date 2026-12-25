// Small pictures of the pictures in a backup. Every one of them is read out of the backup and
// decrypted by the server, which does only a few at a time: so just the ones in view are asked for,
// three at a time, and what was drawn once is kept small as long as the page is open.

import type { SnapshotEntry } from "./api";
import { fetchPreview } from "./ease";
import { lastName } from "./paths";

/** What the server shows as a picture (`server/src/preview.rs`), by the end of the name. */
const PICTURES = /\.(?:png|jpe?g|jfif|gif|webp|avif)$/i;

/** Larger ones would take too long for a tile. */
const MOST_BYTES = 15 * 1024 * 1024;

const AT_ONCE = 3;
/** So many small pictures stay; the ones seen longest ago go first. */
const KEPT = 200;
const LATER_MS = 5000;
/** A server without room is asked again after a while, but not for ever. */
const TRIES = { later: 4, broken: 2 };

export const THUMB_WIDTH = 288;
export const THUMB_HEIGHT = 216;

export const isPicture = ({ type, path }: Pick<SnapshotEntry, "type" | "path">) =>
  type === "file" && PICTURES.test(lastName(path));

export const isSmallEnough = (size: number | null) => size !== null && size <= MOST_BYTES;

export interface PictureOf {
  thumbs: Thumbs;
  snapshot: number;
  path: string;
}

/** `later` when the server had no room, `none` when there is nothing to show. `broken` can be
 * both: a browser does not say why a picture did not come. */
export type Drawn = HTMLCanvasElement | "later" | "broken" | "none";

interface Wanted {
  snapshot: number;
  path: string;
  tries: number;
  show: (picture: HTMLCanvasElement) => void;
}

const keyOf = ({ snapshot, path }: { snapshot: number; path: string }) =>
  `${String(snapshot)} ${path}`;

export class Thumbs {
  #draw: (snapshot: number, path: string) => Promise<Drawn>;
  #kept = new Map<string, HTMLCanvasElement | "none">();
  #waiting: Wanted[] = [];
  #running = new Set<string>();

  constructor(draw = drawSmall) {
    this.#draw = draw;
  }

  /** Calls `show` once the picture is there, never when it has none. The answer takes it back, for
   * a tile that is out of view again. */
  want(snapshot: number, path: string, show: (picture: HTMLCanvasElement) => void): () => void {
    const wanted = { snapshot, path, tries: 0, show };
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ask = () => {
      this.#waiting.push(wanted);
      this.#next();
    };
    const later = () => {
      timer = setTimeout(ask, LATER_MS);
    };
    this.#later.set(wanted, later);
    ask();
    return () => {
      clearTimeout(timer);
      this.#later.delete(wanted);
      this.#waiting = this.#waiting.filter((other) => other !== wanted);
    };
  }

  /** Those still wanted, each with the way to ask once more after a while. */
  #later = new Map<Wanted, () => void>();

  #next() {
    for (const wanted of [...this.#waiting]) {
      const key = keyOf(wanted);
      const kept = this.#kept.get(key);
      if (kept !== undefined) {
        this.#drop(wanted);
        this.#keep(key, kept);
        if (kept !== "none") wanted.show(kept);
      } else if (this.#running.size < AT_ONCE && !this.#running.has(key)) {
        this.#drop(wanted);
        this.#running.add(key);
        void this.#run(wanted, key);
      }
    }
  }

  async #run(wanted: Wanted, key: string) {
    const drawn = await this.#draw(wanted.snapshot, wanted.path);
    this.#running.delete(key);
    wanted.tries += 1;
    if (drawn === "later" || drawn === "broken") {
      if (wanted.tries < TRIES[drawn]) this.#later.get(wanted)?.();
      else if (drawn === "broken") this.#keep(key, "none");
    } else {
      this.#keep(key, drawn);
      if (drawn !== "none" && this.#later.has(wanted)) wanted.show(drawn);
    }
    this.#next();
  }

  #drop(wanted: Wanted) {
    this.#waiting = this.#waiting.filter((other) => other !== wanted);
  }

  #keep(key: string, drawn: HTMLCanvasElement | "none") {
    this.#kept.delete(key);
    this.#kept.set(key, drawn);
    const [oldest] = this.#kept.keys();
    if (this.#kept.size > KEPT && oldest !== undefined) this.#kept.delete(oldest);
  }
}

async function drawSmall(snapshot: number, path: string): Promise<Drawn> {
  const answer = await fetchPreview(snapshot, path);
  if (!answer.ok) {
    return answer.error === "busy" || answer.error === "unreachable" ? "later" : "none";
  }
  if (answer.value.kind !== "picture") return "none";
  const picture = await loaded(answer.value.address);
  if (!picture) return "broken";
  const small = document.createElement("canvas");
  small.width = THUMB_WIDTH;
  small.height = THUMB_HEIGHT;
  const { naturalWidth: width, naturalHeight: height } = picture;
  if (width === 0 || height === 0) return "none";
  // The middle of it, as large as the tile.
  const scale = Math.max(THUMB_WIDTH / width, THUMB_HEIGHT / height);
  const [across, down] = [THUMB_WIDTH / scale, THUMB_HEIGHT / scale];
  const context = small.getContext("2d");
  if (!context) return "none";
  context.imageSmoothingQuality = "high";
  context.drawImage(
    picture,
    (width - across) / 2,
    (height - down) / 2,
    across,
    down,
    0,
    0,
    THUMB_WIDTH,
    THUMB_HEIGHT,
  );
  return small;
}

const loaded = (address: string) =>
  new Promise<HTMLImageElement | null>((resolve) => {
    const picture = new Image();
    picture.onload = () => {
      resolve(picture);
    };
    picture.onerror = () => {
      resolve(null);
    };
    picture.src = address;
  });
