// Two versions of one file beside each other: what changed in a text, and a picture before and
// after. Both come the way of the preview, and nothing of them becomes part of the page: a text is
// shown as text, a picture as a picture.

import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type SyntheticEvent,
} from "react";

import type { Answer, Platform } from "./api";
import { moment } from "./days";
import {
  changedLines,
  compareLines,
  compareTexts,
  shortened,
  type Piece,
  type TextDiff,
} from "./diff";
import { fetchPreview, type Preview } from "./ease";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime } from "./format";
import { lastName, shownPath } from "./paths";
import { text } from "./text";
import { Dialog, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** One of the versions, in a backup it can be read from. */
export interface Version {
  snapshot: number;
  size: number | null;
  /** When that backup was made, in seconds. */
  backedUpAt: number;
  /** When the file was changed. */
  modifiedMs?: number;
}

interface CompareProps {
  path: string;
  platform: Platform;
  older: Version;
  newer: Version;
  /** All there are, newest first, to choose other ones from. */
  versions?: Version[];
  nowMs: number;
  /** Brings the older one back. */
  restore: (version: Version) => void;
  close: () => void;
}

export function CompareDialog({ path, platform, versions = [], nowMs, ...props }: CompareProps) {
  const [older, setOlder] = useState(props.older);
  const [newer, setNewer] = useState(props.newer);
  const name = shownPath(lastName(path), platform);
  const place = (version: Version) => indexOf(version, versions);
  const canChoose = versions.length > 2;
  return (
    <Dialog title={text("compare.of", { name })} close={props.close} large>
      <div className="compare-pair">
        <VersionPick
          label={text("compare.older")}
          version={older}
          choices={canChoose ? versions.slice(place(newer) + 1) : []}
          choose={setOlder}
          nowMs={nowMs}
        />
        <VersionPick
          label={text("compare.newer")}
          version={newer}
          choices={canChoose ? versions.slice(0, place(older)) : []}
          choose={setNewer}
          nowMs={nowMs}
        />
      </div>
      <div className="preview compare">
        <Pair
          key={`${String(older.snapshot)} ${String(newer.snapshot)}`}
          path={path}
          older={older.snapshot}
          newer={newer.snapshot}
        />
      </div>
      <div className="actions">
        <button type="button" className="quiet" onClick={props.close}>
          {text("close")}
        </button>
        <button
          type="button"
          onClick={() => {
            props.restore(older);
          }}
        >
          <FileIcon name="restore" />
          {text("compare.restore")}
        </button>
      </div>
    </Dialog>
  );
}

const indexOf = ({ snapshot }: Version, versions: Version[]) =>
  versions.findIndex((version) => version.snapshot === snapshot);

interface VersionPickProps {
  label: string;
  version: Version;
  /** None, when there is nothing to choose. */
  choices: Version[];
  choose: (version: Version) => void;
  nowMs: number;
}

function VersionPick({ label, version, choices, choose, nowMs }: VersionPickProps) {
  const said = ({ modifiedMs, backedUpAt, size }: Version) =>
    [moment(modifiedMs ?? backedUpAt * 1000, nowMs), size !== null && bytes(size)]
      .filter((part) => part !== false)
      .join(", ");
  const id = useId();
  return (
    <div className="compare-version">
      {choices.length === 0 ? <span>{label}</span> : <label htmlFor={id}>{label}</label>}
      {choices.length === 0 ? (
        <strong>{said(version)}</strong>
      ) : (
        <select
          id={id}
          value={indexOf(version, choices)}
          onChange={(event) => {
            const chosen = choices[Number(event.target.value)];
            if (chosen) choose(chosen);
          }}
        >
          {choices.map((choice, at) => (
            <option key={choice.snapshot} value={at}>
              {said(choice)}
            </option>
          ))}
        </select>
      )}
      <small>{text("versions.from", { when: dateTime(version.backedUpAt * 1000) })}</small>
    </div>
  );
}

interface PairProps {
  path: string;
  older: number;
  newer: number;
}

async function fetchPair({ path, older, newer }: PairProps): Promise<Answer<[Preview, Preview]>> {
  const [before, after] = await Promise.all([fetchPreview(older, path), fetchPreview(newer, path)]);
  if (!before.ok) return before;
  if (!after.ok) return after;
  return { ok: true, value: [before.value, after.value] };
}

function Pair({ path, older, newer }: PairProps) {
  const load = useCallback(() => fetchPair({ path, older, newer }), [path, older, newer]);
  const { value, error, reload } = useLoaded(load, null);
  const [failed, setFailed] = useState<"once" | "again" | null>(null);
  if (error === "no_preview") return <Impossible why={text("compare.unlike")} />;
  if (error === "too_large") return <Impossible why={text("error.too_large")} />;
  if (!value || error) return <Waiting error={error} retry={reload} />;
  const [before, after] = value;
  if (before.kind === "text" && after.kind === "text") {
    return <Texts before={before.text} after={after.text} cut={before.cut || after.cut} />;
  }
  if (before.kind === "picture" && after.kind === "picture") {
    return failed === "again" ? (
      <Impossible why={text("preview.broken")} />
    ) : (
      <Pictures
        key={before.address}
        before={before.address}
        after={after.address}
        broken={() => {
          // An address is good for loading once: asked again, there is a new one.
          setFailed(failed === null ? "once" : "again");
          if (failed === null) void reload();
        }}
      />
    );
  }
  return <Impossible why={text("compare.unlike")} />;
}

function Impossible({ why }: { why: string }) {
  return (
    <div className="empty no-preview" role="status">
      <FileIcon name="file" size={40} />
      <p>
        <strong>{why}</strong>
      </p>
    </div>
  );
}

interface PicturesProps {
  before: string;
  after: string;
  broken: () => void;
}

/** One over the other, parted by a line that is drawn from one side to the other. */
function Pictures({ before, after, broken }: PicturesProps) {
  const [share, setShare] = useState(50);
  const [sizes, setSizes] = useState<Partial<Record<"before" | "after", [number, number]>>>({});
  const measure = (which: "before" | "after") => (event: SyntheticEvent<HTMLImageElement>) => {
    const { naturalWidth, naturalHeight } = event.currentTarget;
    setSizes((known) => ({ ...known, [which]: [naturalWidth || 1, naturalHeight || 1] }));
  };
  const { before: old, after: young } = sizes;
  const width = Math.max(old?.[0] ?? 1, young?.[0] ?? 1);
  const height = Math.max(old?.[1] ?? 1, young?.[1] ?? 1);
  const isReady = old !== undefined && young !== undefined;
  const at = `${String(share)}%`;
  return (
    <>
      {!isReady && <Waiting error={null} />}
      <div
        className="split"
        data-ready={isReady || undefined}
        style={{
          aspectRatio: `${String(width)} / ${String(height)}`,
          // As wide as there is room, without getting higher than that.
          inlineSize: `min(100cqi, ${String((width / height) * 100)}cqb, ${String(Math.max(width, 320))}px)`,
        }}
      >
        <img src={before} alt={text("compare.older")} onLoad={measure("before")} onError={broken} />
        <img
          src={after}
          alt={text("compare.newer")}
          onLoad={measure("after")}
          onError={broken}
          style={{ clipPath: `inset(0 0 0 ${at})` }}
        />
        <span className="split-name" aria-hidden="true">
          {text("compare.older")}
        </span>
        <span className="split-name" aria-hidden="true">
          {text("compare.newer")}
        </span>
        <span className="split-line" aria-hidden="true" style={{ left: at }} />
        <input
          type="range"
          min={0}
          max={100}
          value={share}
          aria-label={text("compare.slider")}
          aria-valuetext={text("compare.share", { older: count(share), newer: count(100 - share) })}
          onChange={(event) => {
            setShare(Number(event.target.value));
          }}
        />
      </div>
    </>
  );
}

interface TextsProps {
  before: string;
  after: string;
  /** Whether one of them is only the beginning of its file. */
  cut: boolean;
}

function Texts({ before, after, cut }: TextsProps) {
  const [diff, setDiff] = useState<TextDiff | null>();
  useEffect(() => {
    // After the browser has drawn that something is going on.
    const timer = setTimeout(() => {
      setDiff(compareTexts(before, after, { cut }));
    }, 0);
    return () => {
      clearTimeout(timer);
    };
  }, [before, after, cut]);
  if (diff === undefined) {
    return (
      <p role="status" className="muted">
        {text("compare.working")}
      </p>
    );
  }
  if (diff === null) return <Impossible why={text("compare.too_long")} />;
  const { removed, added } = changedLines(diff);
  const said =
    removed + added > 0
      ? `${text("compare.removed", { count: removed })}, ${text("compare.added", { count: added })}`
      : text(diff.onlyLineEnds ? "compare.line_ends" : cut ? "compare.same_part" : "compare.same");
  return (
    <div className="compare-text">
      <p role="status" className="compare-said">
        {said}
      </p>
      {cut && <p className="notice">{text("compare.cut")}</p>}
      {removed + added > 0 && <Lines diff={diff} />}
    </div>
  );
}

type Row =
  | { kind: "same"; before: number; after: number }
  | { kind: "changed"; before: number | null; after: number | null }
  | { kind: "folded"; block: number; hidden: number };

/** So many lines around a change stay. */
const AROUND = 3;
/** A shorter part is not worth a button. */
const FEWEST_FOLDED = 4;
/** So many come at a click, and at once. */
const UNFOLDED = 200;
const ROWS = 400;

/** What there is to see, with the parts that are the same folded but for what was opened. */
function rowsOf({ blocks }: TextDiff, opened: ReadonlyMap<number, number>, most: number): Row[] {
  const rows: Row[] = [];
  for (const [block, { same, before, after }] of blocks.entries()) {
    if (rows.length > most) break;
    const [olds, news] = [before[1] - before[0], after[1] - after[0]];
    const length = Math.max(olds, news);
    const head = same ? (block === 0 ? 0 : AROUND) + (opened.get(block) ?? 0) : length;
    const tail = block === blocks.length - 1 ? 0 : AROUND;
    const hidden = length - head - tail;
    const isFolded = same && hidden >= FEWEST_FOLDED;
    for (let at = 0; at < length && rows.length <= most; at += 1) {
      if (isFolded && at === head) {
        rows.push({ kind: "folded", block, hidden });
        at += hidden;
      }
      if (at >= length) break;
      if (same) rows.push({ kind: "same", before: before[0] + at, after: after[0] + at });
      else {
        rows.push({
          kind: "changed",
          before: at < olds ? before[0] + at : null,
          after: at < news ? after[0] + at : null,
        });
      }
    }
  }
  return rows;
}

function Lines({ diff }: { diff: TextDiff }) {
  const [opened, setOpened] = useState<ReadonlyMap<number, number>>(new Map());
  const [most, setMost] = useState(ROWS);
  const lines = useRef<HTMLDivElement>(null);
  const rows = rowsOf(diff, opened, most);
  return (
    <div
      ref={lines}
      className="diff"
      role="region"
      aria-label={text("changes")}
      // It scrolls, also with the keys.
      tabIndex={0}
    >
      {rows.slice(0, most).map((row) => {
        if (row.kind === "folded") {
          const { block, hidden } = row;
          return (
            <button
              key={`folded ${String(block)}`}
              type="button"
              className="diff-fold"
              onClick={() => {
                // The button goes with what it hides.
                if (hidden - UNFOLDED < FEWEST_FOLDED)
                  lines.current?.focus({ preventScroll: true });
                setOpened((before) =>
                  new Map(before).set(block, (before.get(block) ?? 0) + UNFOLDED),
                );
              }}
            >
              {text("compare.folded", { count: hidden })}
            </button>
          );
        }
        return (
          <Line
            key={`${String(row.before)} ${String(row.after)}`}
            row={row}
            before={row.before === null ? undefined : diff.before[row.before]}
            after={row.after === null ? undefined : diff.after[row.after]}
          />
        );
      })}
      {rows.length > most && (
        <button
          type="button"
          className="quiet more"
          onClick={() => {
            setMost(most + ROWS);
          }}
        >
          {text("more")}
        </button>
      )}
    </div>
  );
}

interface LineProps {
  row: Exclude<Row, { kind: "folded" }>;
  before: string | undefined;
  after: string | undefined;
}

function Line({ row, before = "", after = "" }: LineProps) {
  const isPair = row.kind === "changed" && row.before !== null && row.after !== null;
  const [old, young] = useMemo((): [Piece[], Piece[]] => {
    const [left, right] = [shortened(before, after), shortened(after, before)];
    const whole = (line: string) => [{ text: line, changed: false }];
    return (isPair ? compareLines(left, right) : null) ?? [whole(left), whole(right)];
  }, [before, after, isPair]);
  const isChanged = row.kind === "changed";
  return (
    <div className="diff-row" data-changed={isChanged || undefined}>
      <Side number={row.before} pieces={old} what={isChanged ? "removed" : null} />
      {/* Beside each other the eye wants both; read out, one is enough. */}
      <Side
        number={row.after}
        pieces={young}
        what={isChanged ? "added" : null}
        again={!isChanged}
      />
    </div>
  );
}

interface SideProps {
  /** The line, counted from zero; `null` where the other side has one more. */
  number: number | null;
  pieces: Piece[];
  what: "removed" | "added" | null;
  again?: boolean;
}

function Side({ number, pieces, what, again = false }: SideProps) {
  if (number === null) return <div className="diff-side" data-what="none" />;
  const words = pieces.map(({ text: piece, changed }, at) =>
    changed ? <mark key={at}>{piece}</mark> : piece,
  );
  return (
    <div className="diff-side" data-what={what ?? "same"} aria-hidden={again || undefined}>
      <span className="diff-number" aria-hidden="true">
        {number + 1}
      </span>
      <span className="diff-sign" aria-hidden="true">
        {what === "removed" ? "\u2212" : what === "added" ? "+" : ""}
      </span>
      <span className="diff-text">
        {what !== null && (
          <span className="unseen">
            {text(what === "removed" ? "compare.gone" : "compare.new")}{" "}
          </span>
        )}
        {what === "removed" ? <del>{words}</del> : what === "added" ? <ins>{words}</ins> : words}
      </span>
    </div>
  );
}
