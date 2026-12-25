import { useCallback, useEffect, useRef, useState } from "react";

import {
  fetchDevices,
  fetchFolder,
  fetchRun,
  fileAddress,
  searchSnapshot,
  type Answer,
  type Device,
  type ErrorCode,
  type Run,
  type RunDetails,
  type SnapshotEntry,
} from "./api";
import { BackupMenu, KeptMark, LockedMark } from "./BackupActions";
import { serverNow } from "./calendar";
import { zipAddress } from "./ease";
import { DownloadLink, useDownload } from "./download";
import { ExportButton } from "./ExportDialog";
import { FileIcon } from "./FileIcon";
import { FileRow, PickBox, SaveLink } from "./FileRow";
import { bytes, count, dateTime } from "./format";
import { Icon } from "./Icon";
import type { ImagePlace } from "./disks";
import { ImageFiles } from "./ImageFiles";
import { ImageWays } from "./ImageWays";
import { MomentBook, type Moments } from "./moments";
import { isBelow, lastName, parentOf, placeOf, shownPath, wayTo } from "./paths";
import { PreviewDialog, type PreviewFile } from "./Preview";
import { RestoreDialog } from "./RestoreDialog";
import { useRights } from "./rights";
import {
  changesAddress,
  imageAddress,
  Link,
  navigate,
  searchAddress,
  snapshotAddress,
  versionsAddress,
} from "./router";
import { DamagedBackup, shownState, StateMark } from "./RunParts";
import { chooseAll, dropAll, isChosen, isCovered, summary, toggle, type Picked } from "./selection";
import { ShareDialog, type SharedPlace } from "./Shares";
import { remember, remembered } from "./stored";
import { text } from "./text";
import { MomentBar } from "./Timeline";
import { FileTile } from "./FileTile";
import { isPicture, isSmallEnough, Thumbs } from "./thumbs";
import { ErrorText, PageTitle, useLostFocus, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { MAX_SEARCH_CHARS } from "./wire";

interface Backup {
  run: RunDetails;
  devices: Device[];
  source: Device;
  /** What the backup starts with. Nothing above is in it. */
  tops: string[];
  /** The backups of the same job, this one among them. */
  moments: Moments;
  nowMs: number;
}

async function fetchBackup(id: number, book: MomentBook): Promise<Answer<Backup>> {
  const [run, devices, top] = await Promise.all([
    fetchRun(id),
    fetchDevices(),
    fetchFolder(id, null, null),
  ]);
  if (!run.ok) return run;
  if (!devices.ok) return devices;
  // An image has no files: the server answers its folders with 409 `image`.
  if (!top.ok && !run.value.image) return top;
  const source = devices.value.find((known) => known.id === run.value.deviceId);
  if (!source) return { ok: false, error: "not_found" };
  const tops = top.ok ? top.value.entries.map((entry) => entry.path) : [];
  const moments = await book.around(run.value);
  return {
    ok: true,
    value: {
      run: run.value,
      devices: devices.value,
      source,
      tops,
      moments,
      nowMs: serverNow(),
    },
  };
}

interface SnapshotPageProps {
  id: number;
  path: string | null;
  /** Of the image of a disk: then `path` is a folder in there. */
  partition?: number | null;
}

/** Going to another backup of the job keeps the page: the last one stays until the next one is
 * there, and the slider that leads there keeps the focus. */
export function SnapshotPage({ id, path, partition = null }: SnapshotPageProps) {
  const [book] = useState(() => new MomentBook());
  const load = useCallback(() => fetchBackup(id, book), [id, book]);
  const { value, error, reload } = useLoaded(load, null);
  const [chosen, setChosen] = useState<Picked[]>([]);
  const [restoring, setRestoring] = useState<Picked[] | null>(null);
  const [sharing, setSharing] = useState<SharedPlace | null>(null);
  const { manage } = useRights();
  const share = manage
    ? (path: string, folder = false) => {
        setSharing({ snapshot: id, path, folder });
      }
    : undefined;
  const [shownFiles, setShownFiles] = useState<{ files: PreviewFile[]; start: number } | null>(
    null,
  );
  // What was chosen and opened belongs to the backup it was chosen in.
  const [seen, setSeen] = useState(id);
  if (seen !== id) {
    setSeen(id);
    setChosen([]);
    setRestoring(null);
    setSharing(null);
    setShownFiles(null);
  }
  if (!value || (value.run.id !== id && error)) return <Waiting error={error} retry={reload} />;
  if (value.run.image) {
    const place = partition === null ? null : { partition, path };
    return <ImageBackup open={id} book={book} backup={value} place={place} reload={reload} />;
  }
  const { run, source, devices, tops, moments, nowMs } = value;
  // The next backup is on its way, and what is still shown is not the one that was asked for.
  const loading = run.id !== id;
  const steps = path === null ? [] : wayTo(path);
  const preview = (entries: SnapshotEntry[], entry: SnapshotEntry) => {
    const files = entries.filter(({ type }) => type === "file");
    setShownFiles({
      files: files.map(({ path, size }) => ({
        snapshot: run.id,
        path,
        size,
        backedUpAt: run.startedAt,
      })),
      start: files.indexOf(entry),
    });
  };
  const shown = steps.filter((step) => tops.some((top) => step === top || isBelow(step, top)));
  return (
    <>
      <PageTitle key={run.jobId} title={run.jobName}>
        <button
          type="button"
          className="quiet"
          disabled={loading}
          onClick={() => {
            setRestoring([]);
          }}
        >
          <FileIcon name="restore" />
          {text("restore.all")}
        </button>
        <OpenedMenu key={run.id} run={run} nowMs={nowMs} reload={reload} />
      </PageTitle>
      <About run={run} source={source} nowMs={nowMs} />
      <MomentBar
        key={`moments ${String(run.jobId)}`}
        open={id}
        run={run}
        moments={moments}
        book={book}
        nowMs={nowMs}
        go={(other, how) => {
          navigate(snapshotAddress(other, path), how);
        }}
      />
      {run.state !== "succeeded" && (
        <p className="backup-state">
          <StateMark state={shownState(run)} />
          <Link to={`/runs/${String(run.id)}`}>{text("run.details")}</Link>
        </p>
      )}
      {run.damaged && <DamagedBackup />}
      {moments.runs.length > 1 && (
        <p>
          <Link to={changesAddress(run.id, null)} className="with-sign">
            <FileIcon name="compare" size={18} />
            {text("changes")}
          </Link>
        </p>
      )}
      <p className="muted">{text("browse.hint")}</p>
      <section
        className="card browse"
        aria-label={text("browse.files")}
        aria-busy={loading || undefined}
        inert={loading}
      >
        <nav aria-label={text("picker.way")} className="way crumbs">
          <Link to={snapshotAddress(run.id, null)} current={path === null}>
            {run.jobName}
          </Link>
          {shown.map((step) => (
            <Link
              key={step}
              to={snapshotAddress(run.id, step)}
              current={step === path}
              title={shownPath(step, source.platform)}
            >
              {shownPath(lastName(step), source.platform)}
            </Link>
          ))}
        </nav>
        <Browse
          key={path ?? ""}
          snapshot={run.id}
          path={path}
          source={source}
          rootName={run.jobName}
          tops={tops}
          chosen={chosen}
          choose={setChosen}
          preview={preview}
          share={share}
        />
      </section>
      <Chosen
        chosen={chosen}
        clear={() => {
          setChosen([]);
        }}
        restore={() => {
          setRestoring(chosen);
        }}
      />
      {shownFiles && (
        <PreviewDialog
          {...shownFiles}
          source={source}
          restore={({ path, size }) => {
            setShownFiles(null);
            setRestoring([{ path, type: "file", size }]);
          }}
          share={
            share &&
            (({ path }) => {
              setShownFiles(null);
              share(path);
            })
          }
          close={() => {
            setShownFiles(null);
          }}
        />
      )}
      {sharing && (
        <ShareDialog
          file={sharing}
          platform={source.platform}
          close={() => {
            setSharing(null);
          }}
        />
      )}
      {restoring && (
        <RestoreDialog
          key={run.id}
          run={run}
          source={source}
          devices={devices}
          chosen={restoring}
          close={() => {
            setRestoring(null);
          }}
        />
      )}
    </>
  );
}

function About({ run, source, nowMs }: { run: Run; source: Device; nowMs: number }) {
  return (
    <p className="subtitle">
      <Icon name="computer" />
      <Link to={`/devices/${String(source.id)}`}>{source.name}</Link>
      {run.kept !== undefined && <KeptMark label={run.kept} />}
      <LockedMark run={run} nowMs={nowMs} />
    </p>
  );
}

interface OpenedMenuProps {
  run: Run;
  nowMs: number;
  reload: () => Promise<void>;
}

/** Keeping and deleting the backup that is open. Once it is gone, its job is what is left. */
function OpenedMenu({ run, nowMs, reload }: OpenedMenuProps) {
  return (
    <BackupMenu
      run={run}
      nowMs={nowMs}
      changed={(changes) => {
        if (changes.some((change) => "deleted" in change)) {
          navigate(`/jobs/${String(run.jobId)}`, "replace");
        } else void reload();
      }}
    />
  );
}

interface ImageBackupProps {
  /** The one the page is about, which may still be loading. */
  open: number;
  book: MomentBook;
  backup: Backup;
  /** The folder that is open inside the image of a disk. */
  place: ImagePlace | null;
  reload: () => Promise<void>;
}

/** A backup of an image: it goes back as a whole, and of a disk files come out of it as well. */
function ImageBackup({ open, book, backup, place, reload }: ImageBackupProps) {
  const { run, source, devices, moments, nowMs } = backup;
  const { manage } = useRights();
  return (
    <>
      <PageTitle key={run.jobId} title={run.jobName}>
        <OpenedMenu key={run.id} run={run} nowMs={nowMs} reload={reload} />
      </PageTitle>
      <About run={run} source={source} nowMs={nowMs} />
      <MomentBar
        key={`moments ${String(run.jobId)}`}
        open={open}
        run={run}
        moments={moments}
        book={book}
        go={(id, how) => {
          navigate(
            place && manage
              ? imageAddress(id, place.partition, place.path)
              : snapshotAddress(id, null),
            how,
          );
        }}
        nowMs={nowMs}
      />
      {run.state !== "succeeded" && (
        <p className="backup-state">
          <StateMark state={shownState(run)} />
          <Link to={`/runs/${String(run.id)}`}>{text("run.details")}</Link>
        </p>
      )}
      {run.damaged && <DamagedBackup />}
      {!manage ? (
        <section className="card image-backup" aria-label={text("image")}>
          <p className="muted">{text("given.image")}</p>
        </section>
      ) : place ? (
        <ImageFiles key={run.id} run={run} place={place} />
      ) : (
        <ImageWays key={run.id} run={run} source={source} devices={devices} />
      )}
    </>
  );
}

interface ChosenProps {
  chosen: Picked[];
  clear: () => void;
  restore: () => void;
}

/** What is chosen, always in reach at the bottom, with the one thing to do with it. */
function Chosen({ chosen, clear, restore }: ChosenProps) {
  const { files, folders, bytes: size } = summary(chosen);
  const parts = [
    files > 0 && text("browse.files.count", { count: count(files), size: bytes(size) }),
    folders > 0 && text("browse.folders.count", { count: count(folders) }),
  ].filter((part) => part !== false);
  const said = chosen.length === 0 ? "" : text("browse.chosen", { count: count(chosen.length) });
  return (
    <>
      <p role="status" className="unseen">
        {said}
      </p>
      {chosen.length > 0 && (
        <div className="chosen-bar">
          <p>
            <strong>{said}</strong>
            <small>{parts.join(", ")}</small>
          </p>
          <div className="actions">
            <button type="button" className="quiet" onClick={clear}>
              {text("browse.clear")}
            </button>
            <button type="button" onClick={restore}>
              <FileIcon name="restore" />
              {text("restore")}
            </button>
          </div>
        </div>
      )}
    </>
  );
}

/** How long typing rests before the search goes out. */
const SEARCH_DELAY_MS = 300;

interface BrowseProps {
  snapshot: number;
  path: string | null;
  source: Device;
  rootName: string;
  tops: string[];
  chosen: Picked[];
  choose: (chosen: Picked[]) => void;
  /** Shows a file, with the ones around it. */
  preview: (entries: SnapshotEntry[], entry: SnapshotEntry) => void;
  /** Makes a link to a file or folder, for the admin. */
  share: ((path: string, folder?: boolean) => void) | undefined;
}

/** A folder, or what a search through the whole backup finds; a new folder starts without one. */
function Browse(props: BrowseProps) {
  const { snapshot, path, source, rootName, tops, chosen, choose, preview, share } = props;
  const [typed, setTyped] = useState("");
  const [query, setQuery] = useState("");
  const [here, setHere] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => {
      setQuery(typed.trim());
    }, SEARCH_DELAY_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [typed]);
  const within = here && path !== null ? path : null;
  return (
    <>
      <div className="browse-search">
        <div className="search">
          <FileIcon name="search" size={18} />
          <input
            type="search"
            aria-label={text("browse.search")}
            placeholder={text("browse.search")}
            value={typed}
            maxLength={MAX_SEARCH_CHARS}
            onChange={(event) => {
              setTyped(event.target.value);
            }}
          />
        </div>
        {path !== null && (
          <label className="search-here">
            <input
              type="checkbox"
              checked={here}
              onChange={(event) => {
                setHere(event.target.checked);
              }}
            />
            {text("browse.search.here")}
          </label>
        )}
      </div>
      {query === "" ? (
        <Folder
          snapshot={snapshot}
          path={path}
          source={source}
          rootName={rootName}
          chosen={chosen}
          choose={choose}
          preview={preview}
          share={share}
        />
      ) : (
        <Found
          key={`${String(snapshot)} ${within ?? ""}\n${query}`}
          snapshot={snapshot}
          query={query}
          within={within}
          source={source}
          tops={tops}
          chosen={chosen}
          choose={choose}
          preview={preview}
          share={share}
        />
      )}
    </>
  );
}

interface FoundProps {
  snapshot: number;
  query: string;
  /** Only below this folder; `null` is the whole backup. */
  within: string | null;
  source: Device;
  tops: string[];
  chosen: Picked[];
  choose: (chosen: Picked[]) => void;
  /** Shows a file, with the ones around it. */
  preview: (entries: SnapshotEntry[], entry: SnapshotEntry) => void;
  /** Makes a link to a file or folder, for the admin. */
  share: ((path: string, folder?: boolean) => void) | undefined;
}

/** What a search finds, in pieces: a part of a big backup can hold nothing and still go on. */
function Found(props: FoundProps) {
  const { snapshot, query, within, source, tops, chosen, choose, preview, share } = props;
  const load = useCallback(
    () => searchSnapshot(snapshot, query, { path: within }),
    [snapshot, query, within],
  );
  const { value, error, reload } = useLoaded(load, null);
  const [later, setLater] = useState<{ entries: SnapshotEntry[]; next: string | null }>();
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  const [loading, setLoading] = useState(false);
  const entries = [...(value?.entries ?? []), ...(later?.entries ?? [])];
  const next = later ? later.next : (value?.next ?? null);
  const goOn = useCallback(async () => {
    if (next === null) return;
    setLoading(true);
    const answer = await searchSnapshot(snapshot, query, { path: within, after: next });
    setLoading(false);
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    setLater((before) => ({
      entries: [...(before?.entries ?? []), ...answer.value.entries],
      next: answer.value.next,
    }));
  }, [snapshot, query, within, next]);
  // Until something turns up, the search goes on by itself through the rest of the backup.
  const looking = value !== undefined && entries.length === 0 && next !== null && !moreError;
  useEffect(() => {
    if (!looking || loading) return;
    const timer = setTimeout(() => void goOn(), 0);
    return () => {
      clearTimeout(timer);
    };
  }, [looking, loading, goOn]);

  if (!value) {
    return error === "query" ? (
      <ErrorText error={error} />
    ) : (
      <Waiting error={error} retry={reload} />
    );
  }
  const said =
    looking || loading
      ? text("loading")
      : entries.length === 0
        ? text("browse.search.none", { query })
        : text("browse.search.found", { count: count(entries.length) });
  // A search that broke off has not looked everywhere, so it does not say that nothing is there.
  const broken = moreError !== null && !loading;
  return (
    <div className="folder">
      <p
        role="status"
        className={entries.length === 0 && !broken ? "empty browse-empty" : "unseen"}
      >
        {broken ? "" : said}
      </p>
      {entries.length > 0 && (
        <ul className="entries">
          {entries.map((entry) => (
            <Entry
              key={entry.path}
              entry={entry}
              snapshot={snapshot}
              source={source}
              place={placeOf(entry.path, tops)}
              chosen={chosen}
              choose={choose}
              open={() => {
                preview(entries, entry);
              }}
              share={share}
            />
          ))}
        </ul>
      )}
      {!looking && !broken && (
        <p>
          <Link to={searchAddress(source.id, query)}>{text("search.everywhere")}</Link>
        </p>
      )}
      <ErrorText error={moreError} />
      {broken && (
        <button type="button" className="quiet more" onClick={() => void goOn()}>
          {text("retry")}
        </button>
      )}
      {next !== null && entries.length > 0 && !broken && (
        <button type="button" className="quiet more" disabled={loading} onClick={() => void goOn()}>
          {text("browse.search.more")}
        </button>
      )}
    </div>
  );
}

interface FolderProps {
  snapshot: number;
  path: string | null;
  source: Device;
  rootName: string;
  chosen: Picked[];
  choose: (chosen: Picked[]) => void;
  /** Shows a file, with the ones around it. */
  preview: (entries: SnapshotEntry[], entry: SnapshotEntry) => void;
  /** Makes a link to a file or folder, for the admin. */
  share: ((path: string, folder?: boolean) => void) | undefined;
}

function Folder(props: FolderProps) {
  const { snapshot, path, source, rootName, chosen, choose, preview, share } = props;
  const load = useCallback(async () => {
    const answer = await fetchFolder(snapshot, path, null);
    // A folder that was not there yet, or no more, is an answer of its own: it must not leave the
    // files of another backup standing.
    const isMissing = !answer.ok && answer.error === "not_found" && path !== null;
    if (!answer.ok && !isMissing) return answer;
    const value = { snapshot, folder: answer.ok ? answer.value : null };
    return { ok: true, value } satisfies Answer<unknown>;
  }, [snapshot, path]);
  const { value, error, reload } = useLoaded(load, null);
  // The one shown is of the last backup while the next one is on its way.
  const from = value?.snapshot ?? snapshot;
  const part = useLostFocus<HTMLDivElement>(value !== undefined);
  const [later, setLater] = useState<{
    snapshot: number;
    entries: SnapshotEntry[];
    next: string | null;
  }>();
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  const [loading, setLoading] = useState(false);
  const all = useRef<HTMLInputElement>(null);
  const further = later?.snapshot === from ? later : undefined;
  const entries = [...(value?.folder?.entries ?? []), ...(further?.entries ?? [])];
  const next = further ? further.next : (value?.folder?.next ?? null);
  const loadMore = async () => {
    if (next === null) return;
    setLoading(true);
    const answer = await fetchFolder(from, path, next);
    setLoading(false);
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    setLater((before) => ({
      snapshot: from,
      entries: [...(before?.snapshot === from ? before.entries : []), ...answer.value.entries],
      next: answer.value.next,
    }));
  };
  const [asTiles, setAsTiles] = useState(() => remembered("files") === "tiles");
  const [thumbs] = useState(() => new Thumbs());
  const pictures = entries.some(isPicture);
  const tiles = pictures && asTiles;
  const open = entries.filter((entry) => !isCovered(chosen, entry.path));
  const every = open.length > 0 && open.every((entry) => isChosen(chosen, entry.path));
  const some = open.some((entry) => isChosen(chosen, entry.path));
  useEffect(() => {
    if (all.current) all.current.indeterminate = some && !every;
  });

  if (!value || (error && from !== snapshot)) return <Waiting error={error} retry={reload} />;
  if (!value.folder) {
    return (
      <div role="alert" className="empty browse-empty">
        <p>{text("browse.missing")}</p>
        <Link to={snapshotAddress(from, null)}>{text("browse.start")}</Link>
      </div>
    );
  }
  const label = path === null ? rootName : shownPath(path, source.platform);
  if (entries.length === 0) {
    return (
      <div ref={part} tabIndex={-1} role="group" aria-label={label}>
        <p className="empty browse-empty">{text("folder.empty")}</p>
      </div>
    );
  }
  return (
    <div
      ref={part}
      tabIndex={-1}
      role="group"
      aria-label={label}
      className="folder"
      inert={from !== snapshot}
    >
      <div className="folder-tools">
        <label className="pick-all">
          <input
            ref={all}
            type="checkbox"
            checked={every}
            disabled={open.length === 0}
            onChange={() => {
              choose(every ? dropAll(chosen, open) : chooseAll(chosen, open));
            }}
          />
          {text("browse.all")}
        </label>
        {pictures && <ViewSwitch tiles={tiles} show={setAsTiles} />}
        <DownloadLink
          href={zipAddress(from, path)}
          download={`${path === null ? rootName : lastName(path)}.zip`}
        >
          <FileIcon name="zip" />
          {text(path === null ? "zip.all" : "zip.this")}
        </DownloadLink>
        {share && path !== null && <ExportButton snapshot={snapshot} path={path} />}
      </div>
      <ul className={tiles ? "file-tiles" : "entries"}>
        {entries.map((entry) => (
          <Entry
            key={`${String(from)} ${entry.path}`}
            entry={entry}
            snapshot={from}
            source={source}
            place={path === null ? { folder: null, shown: entry.path } : null}
            chosen={chosen}
            choose={choose}
            open={() => {
              preview(entries, entry);
            }}
            share={share}
            thumbs={tiles ? thumbs : undefined}
          />
        ))}
      </ul>
      <ErrorText error={moreError} />
      {next !== null && (
        <button
          type="button"
          className="quiet more"
          disabled={loading}
          onClick={() => void loadMore()}
        >
          {text("more")}
        </button>
      )}
    </div>
  );
}

/** Names with their facts, or pictures: the browser remembers what was chosen. */
function ViewSwitch({ tiles, show }: { tiles: boolean; show: (tiles: boolean) => void }) {
  return (
    <div className="segments" role="group" aria-label={text("files.view")}>
      {[false, true].map((one) => (
        <button
          key={String(one)}
          type="button"
          aria-pressed={one === tiles}
          onClick={() => {
            remember("files", one ? "tiles" : "list");
            show(one);
          }}
        >
          {text(one ? "files.tiles" : "files.list")}
        </button>
      ))}
    </div>
  );
}

interface EntryProps {
  entry: SnapshotEntry;
  snapshot: number;
  source: Device;
  /**
   * Where it lies, shown below its name: for what the backup starts with its whole path, for a
   * found entry its folder as a way there. `null` in a folder, where that is plain.
   */
  place: { folder: string | null; shown: string } | null;
  chosen: Picked[];
  choose: (chosen: Picked[]) => void;
  open: () => void;
  share: ((path: string, folder?: boolean) => void) | undefined;
  /** Shown as a tile, with its picture from here. */
  thumbs?: Thumbs | undefined;
}

interface ShareButtonProps {
  name: string;
  folder?: boolean;
  start: () => void;
}

function ShareButton({ name, folder = false, start }: ShareButtonProps) {
  return (
    <button
      type="button"
      className={`quiet download share-file${folder ? " share-folder" : ""}`}
      aria-label={text("share.of", { name })}
      title={text("share.of", { name })}
      onClick={start}
    >
      <FileIcon name="share" />
    </button>
  );
}

function Entry(props: EntryProps) {
  const { entry, snapshot, source, place, chosen, choose, open, share, thumbs } = props;
  const { path, type } = entry;
  const href = type === "directory" ? zipAddress(snapshot, path) : fileAddress(snapshot, path);
  const download = useDownload(href);
  const name = shownPath(place ? lastName(path) : entry.name, source.platform);
  const found = place !== null && place.shown !== path;
  const covered = isCovered(chosen, path);
  const checked = covered || isChosen(chosen, path);
  const facts = [entry.size !== null && bytes(entry.size), dateTime(entry.modifiedMs)].filter(
    (fact) => fact !== false,
  );
  const Row = thumbs ? FileTile : FileRow;
  return (
    <Row
      picture={
        thumbs && isPicture(entry) && isSmallEnough(entry.size)
          ? { thumbs, snapshot, path }
          : undefined
      }
      type={type}
      name={name}
      to={type === "directory" ? snapshotAddress(snapshot, path) : undefined}
      open={type === "file" ? open : undefined}
      chosen={checked}
      pick={
        <PickBox
          name={name}
          checked={checked}
          covered={covered}
          change={() => {
            choose(toggle(chosen, entry));
          }}
        />
      }
      mark={download.said}
      actions={
        type === "file" ? (
          <>
            <Link
              to={versionsAddress(source.id, path)}
              className="button quiet download"
              label={text("versions.of", { name })}
              title={text("versions.of", { name })}
            >
              <Icon name="versions" />
            </Link>
            {share && (
              <ShareButton
                name={name}
                start={() => {
                  share(path);
                }}
              />
            )}
            <SaveLink
              href={href}
              download={entry.name}
              label={text("browse.download", { name })}
              start={download.start}
            />
          </>
        ) : (
          type === "directory" && (
            <>
              {share && (
                <ShareButton
                  name={name}
                  folder
                  start={() => {
                    share(path, true);
                  }}
                />
              )}
              <SaveLink
                href={href}
                download={`${lastName(path)}.zip`}
                label={text("zip.of", { name })}
                zip
                start={download.start}
              />
            </>
          )
        )
      }
    >
      {place && !found && `${shownPath(place.shown, source.platform)}, `}
      {place && found && (
        <>
          <Link
            to={snapshotAddress(snapshot, place.folder)}
            className="entry-place"
            title={shownPath(parentOf(path) ?? path, source.platform)}
          >
            {shownPath(place.shown, source.platform)}
          </Link>
          {", "}
        </>
      )}
      {type === "symlink" && `${text("file.link")}, `}
      {facts.join(", ")}
    </Row>
  );
}
