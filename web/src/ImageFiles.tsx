import { useCallback, useRef, useState, type MouseEvent } from "react";

import type { Answer, ErrorCode, Run } from "./api";
import {
  fetchImageFolder,
  fetchImagePartitions,
  imageFileAddress,
  imageZipAddress,
  tryDownload,
  type ImageEntry,
  type ImagePlace,
} from "./disks";
import { FileIcon } from "./FileIcon";
import { FileRow, SaveLink } from "./FileRow";
import { bytes, dateTime, inTime } from "./format";
import { partitionName } from "./ImageWays";
import { plain } from "./paths";
import { imageAddress, Link, snapshotAddress } from "./router";
import { text } from "./text";
import { ErrorText, useLostFocus, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const nameIn = (path: string) => path.split("/").at(-1) ?? path;
/** Every folder on the way to a path, the path itself last. */
const waysTo = (path: string) =>
  path.split("/").map((_, at, names) => names.slice(0, at + 1).join("/"));

/** The server learns in this time that nobody takes what was only asked for, and has its place free
 * for the download itself. */
const LET_GO_MS = 300;

type Refused = Extract<Answer<unknown>, { ok: false }>;

/**
 * A browser only says that a download failed. So the server is asked first: what it refuses is
 * said here with its reason, everything else goes to the browser.
 */
function useDownload() {
  const [refused, setRefused] = useState<Refused | null>(null);
  const [asking, setAsking] = useState(false);
  const passed = useRef(false);
  const ask = async (link: HTMLAnchorElement) => {
    setAsking(true);
    setRefused(null);
    const answer = await tryDownload(link.getAttribute("href") ?? "");
    if (answer.ok) {
      await new Promise((resolve) => setTimeout(resolve, LET_GO_MS));
      passed.current = true;
      link.click();
    } else {
      setRefused(answer);
    }
    setAsking(false);
  };
  const start = (event: MouseEvent<HTMLAnchorElement>) => {
    if (event.isDefaultPrevented()) return;
    if (passed.current) {
      passed.current = false;
      return;
    }
    event.preventDefault();
    if (!asking) void ask(event.currentTarget);
  };
  const said = refused ? (
    <DownloadError refused={refused} />
  ) : (
    asking && <small role="status">{text("loading")}</small>
  );
  return { start, said };
}

function DownloadError({ refused: { error, retryAfter } }: { refused: Refused }) {
  return (
    <span role="alert" className="error">
      {error === "busy" && retryAfter !== undefined
        ? text("error.busy.after", { when: inTime(retryAfter, "second") })
        : text(`error.${error}`)}
    </span>
  );
}

/** A folder inside the image of a disk: open folders, load files, load a folder as a ZIP. */
export function ImageFiles({ run, place }: { run: Run; place: ImagePlace }) {
  const { partition, path } = place;
  const load = useCallback(() => fetchImagePartitions(run.id), [run.id]);
  const { value: partitions } = useLoaded(load, null);
  const known = partitions?.find(({ number }) => number === partition);
  const root = partitionName(known ?? { label: null, number: partition });
  const steps = path === null ? [] : waysTo(path);
  return (
    <section className="card browse" aria-label={text("browse.files")}>
      <nav aria-label={text("picker.way")} className="way crumbs">
        <Link to={snapshotAddress(run.id, null)}>{run.jobName}</Link>
        <Link to={imageAddress(run.id, partition, null)} current={path === null}>
          {root}
        </Link>
        {steps.map((step) => (
          <Link key={step} to={imageAddress(run.id, partition, step)} current={step === path}>
            {plain(nameIn(step))}
          </Link>
        ))}
      </nav>
      <ImageFolderList
        key={`${String(partition)} ${path ?? ""}`}
        snapshot={run.id}
        partition={partition}
        path={path}
        name={path === null ? root : nameIn(path)}
      />
    </section>
  );
}

interface ImageFolderListProps extends ImagePlace {
  snapshot: number;
  name: string;
}

function ImageFolderList({ snapshot, partition, path, name }: ImageFolderListProps) {
  const load = useCallback(
    () => fetchImageFolder(snapshot, { partition, path }, null),
    [snapshot, partition, path],
  );
  const { value, error, reload } = useLoaded(load, null);
  const part = useLostFocus<HTMLDivElement>(value !== undefined);
  const [later, setLater] = useState<{ entries: ImageEntry[]; next: string | null }>();
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  const [loading, setLoading] = useState(false);
  const download = useDownload();
  if (!value) {
    // A path no folder can have is refused as such.
    return error === "not_found" || error === "query" ? (
      <div role="alert" className="empty browse-empty">
        <p>{text("browse.missing")}</p>
        <Link to={snapshotAddress(snapshot, null)}>{text("browse.start")}</Link>
      </div>
    ) : (
      <Waiting error={error} retry={reload} />
    );
  }
  const entries = [...value.entries, ...(later?.entries ?? [])];
  const next = later ? later.next : value.next;
  const loadMore = async () => {
    if (next === null) return;
    setLoading(true);
    const answer = await fetchImageFolder(snapshot, { partition, path }, next);
    setLoading(false);
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    setLater((before) => ({
      entries: [...(before?.entries ?? []), ...answer.value.entries],
      next: answer.value.next,
    }));
  };
  /** From the beginning of the folder. */
  const again = async () => {
    setLoading(true);
    await reload();
    setLoading(false);
    setLater(undefined);
    setMoreError(null);
  };
  return (
    <div ref={part} tabIndex={-1} role="group" aria-label={plain(name)} className="folder">
      {entries.length === 0 ? (
        <p className="empty browse-empty">{text("folder.empty")}</p>
      ) : (
        <>
          <div className="folder-tools">
            <a
              className="button quiet"
              href={imageZipAddress(snapshot, { partition, path })}
              download={`${name}.zip`}
              onClick={download.start}
            >
              <FileIcon name="zip" />
              {text(path === null ? "zip.all" : "zip.this")}
            </a>
            {download.said}
          </div>
          {entries.some(({ unreadable }) => unreadable !== null) && (
            <p className="muted">{text("disk.entry.closed")}</p>
          )}
          <ul className="entries">
            {entries.map((entry) => (
              <Entry
                key={entry.name}
                entry={entry}
                snapshot={snapshot}
                place={{ partition, path: path === null ? entry.name : `${path}/${entry.name}` }}
              />
            ))}
          </ul>
        </>
      )}
      <div role="alert">
        {moreError === "query" ? (
          <p className="error">{text("disk.list.broken")}</p>
        ) : (
          <ErrorText error={moreError} />
        )}
      </div>
      {next !== null && (
        <button
          type="button"
          className="quiet more"
          disabled={loading}
          onClick={() => void (moreError === "query" ? again() : loadMore())}
        >
          {text(moreError === "query" ? "retry" : "more")}
        </button>
      )}
    </div>
  );
}

const TYPES = {
  folder: "directory",
  file: "file",
  link: "symlink",
  other: "file",
} as const;

interface EntryProps {
  entry: ImageEntry;
  snapshot: number;
  place: { partition: number; path: string };
}

function Entry({ entry, snapshot, place }: EntryProps) {
  const { kind, unreadable } = entry;
  const download = useDownload();
  const name = plain(entry.name);
  const isOpen = unreadable === null && kind === "folder";
  const facts = [
    kind === "file" && entry.size !== null && bytes(entry.size),
    entry.modifiedMs !== null && dateTime(entry.modifiedMs),
  ].filter((fact) => fact !== false);
  return (
    <FileRow
      type={TYPES[kind]}
      name={name}
      to={isOpen ? imageAddress(snapshot, place.partition, place.path) : undefined}
      mark={
        unreadable !== null ? (
          <small className="entry-closed">{text(`disk.entry.${unreadable}`)}</small>
        ) : (
          download.said
        )
      }
      actions={
        unreadable === null &&
        (kind === "file" ? (
          <SaveLink
            href={imageFileAddress(snapshot, place)}
            download={entry.name}
            label={text("browse.download", { name })}
            start={download.start}
          />
        ) : (
          kind === "folder" && (
            <SaveLink
              href={imageZipAddress(snapshot, place)}
              download={`${entry.name}.zip`}
              label={text("zip.of", { name })}
              zip
              start={download.start}
            />
          )
        ))
      }
    >
      {facts.join(", ")}
    </FileRow>
  );
}
