import { useCallback, useEffect, useId, useState } from "react";

import {
  fetchDevices,
  fetchRun,
  fetchRuns,
  fileAddress,
  MAX_RESTORE_PATHS,
  type Answer,
  type Device,
  type ErrorCode,
  type Run,
} from "./api";
import { serverNow } from "./calendar";
import { CompareDialog } from "./Compare";
import { moment } from "./days";
import { CHANGE_KINDS, fetchChanges, type ChangeKind, type FileChange } from "./ease";
import { useDownload } from "./download";
import { FileIcon } from "./FileIcon";
import { FileRow, PickBox, SaveLink } from "./FileRow";
import { bytes, count, dateTime } from "./format";
import { Icon } from "./Icon";
import { lastName, parentOf, shownPath } from "./paths";
import { PreviewDialog, type PreviewFile } from "./Preview";
import { RestoreDialog } from "./RestoreDialog";
import { changesAddress, Link, navigate, snapshotAddress } from "./router";
import { chooseAll, dropAll, isChosen, isCovered, toggle, type Picked } from "./selection";
import { text } from "./text";
import { ErrorText, PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Compared {
  newer: Run;
  /** `null` for the first backup of a job. */
  older: Run | null;
  /** The backups of the job that can be opened, newest first. */
  moments: Run[];
  devices: Device[];
  source: Device;
  nowMs: number;
}

async function loadCompared(id: number, since: number | null): Promise<Answer<Compared>> {
  const [newer, devices] = await Promise.all([fetchRun(id), fetchDevices()]);
  if (!newer.ok) return newer;
  if (!devices.ok) return devices;
  const source = devices.value.find((device) => device.id === newer.value.deviceId);
  if (!source) return { ok: false, error: "not_found" };
  const job = newer.value.jobId;
  // The newest ones, and those before this one, which may be far back.
  const [latest, before, picked] = await Promise.all([
    fetchRuns({ job, before: null }),
    fetchRuns({ job, before: id }),
    since === null ? null : fetchRun(since),
  ]);
  if (!latest.ok) return latest;
  if (!before.ok) return before;
  if (picked !== null && !picked.ok) return picked;
  const known = new Map(
    [...latest.value, ...before.value, newer.value, ...(picked ? [picked.value] : [])]
      .filter((run) => run.restorable)
      .map((run) => [run.id, run]),
  );
  const moments = [...known.values()].sort((one, other) => other.startedAt - one.startedAt);
  return {
    ok: true,
    value: {
      newer: newer.value,
      older: picked?.value ?? previousOf(newer.value, moments),
      moments,
      devices: devices.value,
      source,
      nowMs: serverNow(),
    },
  };
}

/** The backup before this one; `moments` begins with the newest. */
const previousOf = (run: Run, moments: Run[]) =>
  moments.find((other) => other.startedAt < run.startedAt && other.id !== run.id) ?? null;

/** What is new, changed and gone in a backup against an older one, to take back from there. */
export function ChangesPage({ id, since }: { id: number; since: number | null }) {
  const load = useCallback(() => loadCompared(id, since), [id, since]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { newer, older, source } = value;
  return (
    <>
      <PageTitle title={text("changes")} />
      <p className="subtitle">
        <Icon name="computer" />
        <Link to={`/jobs/${String(newer.jobId)}`}>{newer.jobName}</Link>
        <span className="muted">{source.name}</span>
      </p>
      {older === null ? (
        <p className="card empty">{text("changes.first")}</p>
      ) : (
        <>
          <Pair {...value} older={older} />
          <Changes {...value} older={older} />
        </>
      )}
    </>
  );
}

type PairProps = Compared & { older: Run };

/** Which two are compared. */
function Pair({ newer, older, moments, nowMs }: PairProps) {
  const id = useId();
  const olderOnes = moments.filter((run) => run.startedAt < newer.startedAt);
  const newerOnes = moments.filter((run) => previousOf(run, moments) !== null);
  const option = (run: Run) => (
    <option key={run.id} value={run.id}>
      {moment(run.startedAt * 1000, nowMs)}
    </option>
  );
  return (
    <div className="pair">
      <div className="field">
        <label htmlFor={`${id}-older`}>{text("browse.older")}</label>
        <select
          id={`${id}-older`}
          value={older.id}
          onChange={(event) => {
            navigate(changesAddress(newer.id, Number(event.target.value)), "replace");
          }}
        >
          {olderOnes.map(option)}
        </select>
      </div>
      <FileIcon name="newer" />
      <div className="field">
        <label htmlFor={`${id}-newer`}>{text("browse.newer")}</label>
        <select
          id={`${id}-newer`}
          value={newer.id}
          onChange={(event) => {
            const picked = moments.find((run) => String(run.id) === event.target.value);
            if (!picked) return;
            // The older one stays, as long as it is older.
            const fits = older.startedAt < picked.startedAt;
            navigate(changesAddress(picked.id, fits ? older.id : null), "replace");
          }}
        >
          {newerOnes.map(option)}
        </select>
      </div>
    </div>
  );
}

/** Whether the older backup has nothing to show or save here: the file is new, or was a folder. */
const isOnlyNewer = ({ what, type, sizeBefore }: FileChange) =>
  what === "added" || (what === "changed" && (type !== "file" || sizeBefore === null));

type Shown = ChangeKind | "all";

/** So many lines come by themselves; more on request. */
const LINES = 100;

/** What was read so far of the comparison, page by page. */
interface Read {
  changes: FileChange[];
  next: string | null;
  over: boolean;
}

/** Reads on until there is enough of the kind that is looked at: a page may hold none of it. */
function useChanges(newer: number, older: number, shown: Shown) {
  const [read, setRead] = useState<Read>({ changes: [], next: null, over: false });
  const [wanted, setWanted] = useState(LINES);
  const [error, setError] = useState<ErrorCode | null>(null);
  const have = shown === "all" ? read.changes : read.changes.filter(({ what }) => what === shown);
  const loading = error === null && !read.over && have.length < wanted;
  const { next } = read;
  useEffect(() => {
    if (!loading) return;
    let current = true;
    void fetchChanges(newer, older, next).then((answer) => {
      if (!current) return;
      if (!answer.ok) {
        setError(answer.error);
        return;
      }
      const page = answer.value;
      setRead((before) => ({
        changes: [...before.changes, ...page.changes],
        next: page.next,
        over: page.next === null,
      }));
    });
    return () => {
      current = false;
    };
  }, [loading, newer, older, next]);
  return {
    all: read.changes,
    shown: have.slice(0, wanted),
    over: read.over,
    loading,
    error,
    more: !loading && (have.length > wanted || (!read.over && error === null)),
    goOn: () => {
      setWanted((before) => before + LINES);
    },
    retry: () => {
      setError(null);
    },
  };
}

function Changes({ newer, older, source, devices, nowMs }: PairProps) {
  const [kind, setKind] = useState<Shown>("all");
  const { all, shown, over, loading, error, more, goOn, retry } = useChanges(
    newer.id,
    older.id,
    kind,
  );
  const [chosen, setChosen] = useState<Picked[]>([]);
  const [restoring, setRestoring] = useState<{ run: Run; chosen: Picked[] } | null>(null);
  const [preview, setPreview] = useState<{ files: PreviewFile[]; start: number } | null>(null);
  const [comparing, setComparing] = useState<FileChange | null>(null);
  const { platform } = source;

  // What was changed or deleted is looked at as it was; what was no file then, only as it is now.
  const from = (change: FileChange) => (isOnlyNewer(change) ? newer : older);
  const amount = (which: Shown) => {
    const seen = which === "all" ? all : all.filter(({ what }) => what === which);
    // None so far says nothing while there is more to read.
    if (!over) return seen.length > 0 && `${count(seen.length)}+`;
    return count(seen.length);
  };
  const back = shown.filter(({ what }) => what !== "added");
  const free = back.filter(({ path }) => !isCovered(chosen, path));
  const every = free.length > 0 && free.every(({ path }) => isChosen(chosen, path));
  const open = (change: FileChange) => {
    const files = shown.filter(({ type }) => type === "file");
    setPreview({
      files: files.map((file) => ({
        snapshot: from(file).id,
        path: file.path,
        size: file.what === "changed" ? (file.sizeBefore ?? file.size) : file.size,
        backedUpAt: from(file).startedAt,
      })),
      start: files.indexOf(change),
    });
  };

  return (
    <>
      <p className="muted">
        {text("changes.hint")}{" "}
        <Link to={snapshotAddress(older.id, null)}>{text("changes.whole")}</Link>
      </p>
      <section className="card browse" aria-label={text("changes")}>
        <div className="folder-tools">
          <div className="segments" role="group" aria-label={text("changes.show")}>
            {(["all", ...CHANGE_KINDS] as const).map((which) => (
              <button
                key={which}
                type="button"
                aria-pressed={kind === which}
                onClick={() => {
                  setKind(which);
                }}
              >
                {text(`changes.${which}`)}
                {amount(which) !== false && <small>{amount(which)}</small>}
              </button>
            ))}
          </div>
          {back.length > 0 && back.length <= MAX_RESTORE_PATHS && (
            <label className="pick-all">
              <input
                type="checkbox"
                checked={every}
                disabled={free.length === 0}
                onChange={() => {
                  setChosen(every ? dropAll(chosen, free) : chooseAll(chosen, free));
                }}
              />
              {text(more || loading ? "changes.pick_shown" : "changes.pick_all")}
            </label>
          )}
        </div>
        {(back.length > MAX_RESTORE_PATHS || chosen.length > MAX_RESTORE_PATHS) && (
          <p className="notice" role="status">
            {text("changes.too_many", { count: count(MAX_RESTORE_PATHS) })}{" "}
            <Link to={snapshotAddress(older.id, null)}>{text("changes.whole")}</Link>
          </p>
        )}
        <p role="status" className={shown.length === 0 && !error ? "empty browse-empty" : "unseen"}>
          {loading
            ? text("changes.looking")
            : shown.length === 0 && error
              ? ""
              : shown.length === 0
                ? text(all.length === 0 ? "changes.none" : "changes.none_of_kind")
                : text("browse.search.found", { count: count(shown.length) })}
        </p>
        {shown.length > 0 && (
          <ul className="entries">
            {shown.map((change) => (
              <ChangeRow
                key={`${change.what} ${change.path}`}
                change={change}
                snapshot={from(change).id}
                platform={platform}
                chosen={chosen}
                choose={setChosen}
                open={() => {
                  open(change);
                }}
                compare={
                  change.what === "changed" && !isOnlyNewer(change)
                    ? () => {
                        setComparing(change);
                      }
                    : undefined
                }
              />
            ))}
          </ul>
        )}
        <div role="alert">
          <ErrorText error={error} />
        </div>
        {error !== null && (
          <button type="button" className="quiet more" onClick={retry}>
            {text("retry")}
          </button>
        )}
        {shown.length > 0 && (more || loading) && (
          <button type="button" className="quiet more" disabled={loading} onClick={goOn}>
            {text(loading ? "loading" : "more")}
          </button>
        )}
      </section>
      <div className={chosen.length > 0 ? "chosen-bar" : undefined}>
        <p role="status">
          {chosen.length > 0 && (
            <>
              <strong>{text("browse.chosen", { count: count(chosen.length) })}</strong>
              <small>{text("versions.from", { when: dateTime(older.startedAt * 1000) })}</small>
            </>
          )}
        </p>
        {chosen.length > 0 && (
          <div className="actions">
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setChosen([]);
              }}
            >
              {text("browse.clear")}
            </button>
            <button
              type="button"
              disabled={chosen.length > MAX_RESTORE_PATHS}
              onClick={() => {
                setRestoring({ run: older, chosen });
              }}
            >
              <FileIcon name="restore" />
              {text("restore")}
            </button>
          </div>
        )}
      </div>
      {preview && (
        <PreviewDialog
          {...preview}
          source={source}
          restore={({ snapshot, path, size }) => {
            setPreview(null);
            setRestoring({
              run: snapshot === newer.id ? newer : older,
              chosen: [{ path, type: "file", size }],
            });
          }}
          close={() => {
            setPreview(null);
          }}
        />
      )}
      {comparing && (
        <CompareDialog
          path={comparing.path}
          platform={platform}
          older={{ snapshot: older.id, size: comparing.sizeBefore, backedUpAt: older.startedAt }}
          newer={{ snapshot: newer.id, size: comparing.size, backedUpAt: newer.startedAt }}
          nowMs={nowMs}
          restore={({ size }) => {
            setComparing(null);
            setRestoring({ run: older, chosen: [{ path: comparing.path, type: "file", size }] });
          }}
          close={() => {
            setComparing(null);
          }}
        />
      )}
      {restoring && (
        <RestoreDialog
          {...restoring}
          source={source}
          devices={devices}
          changed={restoring.chosen.some(({ path }) =>
            all.some((change) => change.what === "changed" && change.path === path),
          )}
          close={() => {
            setRestoring(null);
          }}
        />
      )}
    </>
  );
}

interface ChangeRowProps {
  change: FileChange;
  /** The backup it is looked at in. */
  snapshot: number;
  platform: Device["platform"];
  chosen: Picked[];
  choose: (chosen: Picked[]) => void;
  open: () => void;
  /** Both states beside each other, for a file that has two. */
  compare: (() => void) | undefined;
}

function ChangeRow(props: ChangeRowProps) {
  const { change, snapshot, platform, chosen, choose, open, compare } = props;
  const { path, type, what, size, sizeBefore } = change;
  const name = shownPath(lastName(path), platform);
  const covered = isCovered(chosen, path);
  const checked = covered || isChosen(chosen, path);
  const grown = sizeBefore !== null && size !== null && sizeBefore !== size;
  const facts = [
    shownPath(parentOf(path) ?? path, platform),
    size !== null && bytes(size),
    grown && text("changes.before", { size: bytes(sizeBefore) }),
    dateTime(change.modifiedMs),
  ].filter((fact) => fact !== false);
  const href = fileAddress(snapshot, path);
  const download = useDownload(href);
  return (
    <FileRow
      type={type}
      name={name}
      to={type === "directory" ? snapshotAddress(snapshot, path) : undefined}
      open={type === "file" ? open : undefined}
      chosen={checked}
      pick={
        what === "added" ? (
          // Keeps the lines below each other.
          <span className="pick" />
        ) : (
          <PickBox
            name={name}
            checked={checked}
            covered={covered}
            change={() => {
              choose(toggle(chosen, { path, type, size: what === "changed" ? sizeBefore : size }));
            }}
          />
        )
      }
      mark={
        <>
          <span className="change-kind" data-what={what}>
            {text(`changes.${what}`)}
          </span>
          {download.said}
        </>
      }
      actions={
        type === "file" && (
          <>
            {compare && (
              <button
                type="button"
                className="quiet download"
                aria-label={text("compare.of", { name })}
                title={text("compare.of", { name })}
                onClick={compare}
              >
                <FileIcon name="compare" />
              </button>
            )}
            <SaveLink
              href={href}
              download={lastName(path)}
              label={text("browse.download", { name })}
              start={download.start}
            />
          </>
        )
      }
    >
      {facts.join(", ")}
    </FileRow>
  );
}
