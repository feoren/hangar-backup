import { useCallback, useEffect, useRef, useState } from "react";

import {
  changeLatest,
  fetchDevices,
  fetchJobs,
  type Answer,
  type Device,
  type ErrorCode,
  type Job,
} from "./api";
import { isInJob, leftOut, samePattern } from "./exclude";
import { bytes, count } from "./format";
import { Icon } from "./Icon";
import { lastName, shownPath, wayTo } from "./paths";
import { LargeMap } from "./LargeMap";
import { largeAddress, Link } from "./router";
import { remember, remembered } from "./stored";
import {
  fetchLarge,
  MOST_LARGE,
  patternFor,
  type LargeFolders,
  type LargeItem,
} from "./suggestions";
import { text } from "./text";
import { Done, ErrorText, PageTitle, useLostFocus, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Owner {
  job: Job;
  device: Device;
}

async function fetchOwner(id: number): Promise<Answer<Owner>> {
  const [jobs, devices] = await Promise.all([fetchJobs(), fetchDevices()]);
  if (!jobs.ok) return jobs;
  if (!devices.ok) return devices;
  const job = jobs.value.find((known) => known.id === id);
  const device = devices.value.find((known) => known.id === job?.deviceId);
  return job && device ? { ok: true, value: { job, device } } : { ok: false, error: "not_found" };
}

/** What takes the most space in a job, folder by folder, and leaving it out from now on. */
export function LargePage({ id, path }: { id: number; path: string | null }) {
  const load = useCallback(() => fetchOwner(id), [id]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { job, device } = value;
  const [only, ...others] = job.paths;
  // With one folder, a list of just that one says nothing: the page starts inside of it.
  const start = only !== undefined && others.length === 0 ? only : null;
  const at = path === start ? null : path;
  const inJob = (step: string) => isInJob(step, job, device.platform);
  const steps = at === null ? [] : wayTo(at).filter((step) => step !== start && inJob(step));
  return (
    <>
      <PageTitle title={text("large")} />
      <p className="subtitle">
        <Icon name="statistics" />
        <Link to={`/jobs/${String(id)}`}>{job.name}</Link>
      </p>
      <p className="muted">{text("large.hint")}</p>
      <section className="card browse" aria-label={text("large")}>
        <nav aria-label={text("picker.way")} className="way crumbs">
          <Link to={largeAddress(id, null)} current={at === null}>
            {job.name}
          </Link>
          {steps.map((step) => (
            <Link
              key={step}
              to={largeAddress(id, step)}
              current={step === at}
              title={shownPath(step, device.platform)}
            >
              {shownPath(lastName(step), device.platform)}
            </Link>
          ))}
        </nav>
        <Folder key={at ?? ""} owner={value} at={at} start={start} reload={reload} />
      </section>
    </>
  );
}

/** Counting a large backup takes a while: the server asks for patience up to here. */
const PATIENCE_MS = 5 * 60_000;
const pause = (seconds: number) => new Promise((resolve) => setTimeout(resolve, seconds * 1000));

/** Asks again until everything is added up or nobody waits any more; the last answer. */
async function addUp(
  ask: () => Promise<Answer<LargeFolders>>,
  waits: () => boolean,
): Promise<Answer<LargeFolders>> {
  const begun = Date.now();
  for (;;) {
    const answer = await ask();
    if (answer.ok || answer.error !== "busy" || Date.now() - begun > PATIENCE_MS) return answer;
    if (!waits()) return answer;
    await pause(Math.min(30, answer.retryAfter ?? 1));
    if (!waits()) return answer;
  }
}

/** The lists that need a word of explanation instead, with the way on. */
function Nothing({ says, to, label }: { says: string; to: string; label: string }) {
  return (
    <div className="empty large-nothing">
      <p>{says}</p>
      <Link to={to} className="button quiet">
        {label}
      </Link>
    </div>
  );
}

interface FolderProps {
  owner: Owner;
  /** `null` for all of the job. */
  at: string | null;
  /** Its only folder, if there is just one. */
  start: string | null;
  reload: () => Promise<void>;
}

function Folder({ owner, at, start, reload }: FolderProps) {
  const { job, device } = owner;
  const [counting, setCounting] = useState(false);
  const isHere = useRef(true);
  useEffect(() => {
    isHere.current = true;
    return () => {
      isHere.current = false;
    };
  }, []);
  const { id } = job;
  const load = useCallback(async () => {
    const waits = () => {
      setCounting(isHere.current);
      return isHere.current;
    };
    const ask = (path: string | null) => addUp(() => fetchLarge(id, path), waits);
    const answer = await ask(at ?? start);
    // The only path is a single file, or the newest backup is from before it was chosen.
    const isOther = !answer.ok && answer.error === "not_found" && at === null && start !== null;
    const last = isOther ? await ask(null) : answer;
    setCounting(false);
    return last;
  }, [id, at, start]);
  const { value, error, reload: again } = useLoaded(load, null);
  const { sending, error: failed, send } = useSending();
  const [news, setNews] = useState({ said: "", turn: 0 });
  const [asMap, setAsMap] = useState(() => remembered("large") === "map");
  const part = useLostFocus<HTMLDivElement>(value !== undefined);
  const page = `/jobs/${String(id)}`;
  if (error === "no_backup") {
    return <Nothing says={text("large.no_backup")} to={page} label={text("job.open")} />;
  }
  if (error === "not_found") {
    const says = text("large.gone");
    return at === null ? (
      <Nothing says={says} to={page} label={text("job.open")} />
    ) : (
      <Nothing says={says} to={largeAddress(id, null)} label={text("large.top")} />
    );
  }
  if (counting) {
    return (
      <p role="status" className="muted">
        {text("large.counting")}
      </p>
    );
  }
  if (!value) return <Waiting error={error} retry={again} />;

  const change = async (item: LargeItem, out: boolean) => {
    const answer = await send(() => setLeftOut(job.id, item.path, out, device));
    if (!answer?.ok) return;
    await reload();
    const name = shownPath(lastName(item.path), device.platform);
    const said = out
      ? text("large.left_out", { name })
      : answer.value === null
        ? text("large.taken_in", { name })
        : text(answer.value === "pattern" ? "large.pattern" : "large.above");
    setNews(({ turn }) => ({ said, turn: turn + 1 }));
  };
  // One thing alone, or nothing, makes no map.
  const canMap = value.items.filter((item) => item.bytes > 0).length > 1;
  const show = (map: boolean) => {
    remember("large", map ? "map" : "list");
    setAsMap(map);
  };
  return (
    <div ref={part} tabIndex={-1} className="large-folder">
      {news.turn > 0 && <Done key={news.turn}>{news.said}</Done>}
      <Problem error={failed} />
      <div className="folder-tools">
        <p className="muted">{text("large.total", { size: bytes(value.totalBytes) })}</p>
        {canMap && <MapSwitch map={asMap} show={show} />}
      </div>
      {value.items.length === 0 && <p className="muted">{text("folder.empty")}</p>}
      {canMap && asMap ? (
        <LargeMap
          folders={value}
          job={job}
          platform={device.platform}
          showList={() => {
            show(false);
            // The button goes with the map.
            part.current?.focus();
          }}
        />
      ) : (
        <LargeList folders={value} owner={owner} sending={sending} change={change} />
      )}
      {!(canMap && asMap) && value.items.length >= MOST_LARGE && (
        <p className="muted">{text("large.some")}</p>
      )}
    </div>
  );
}

/** The same as lines or as areas: the browser remembers what was chosen. */
function MapSwitch({ map, show }: { map: boolean; show: (map: boolean) => void }) {
  return (
    <div className="segments" role="group" aria-label={text("files.view")}>
      {[false, true].map((one) => (
        <button
          key={String(one)}
          type="button"
          aria-pressed={one === map}
          onClick={() => {
            show(one);
          }}
        >
          {text(one ? "large.map" : "files.list")}
        </button>
      ))}
    </div>
  );
}

const Problem = ({ error }: { error: ErrorCode | null }) => (
  <div role="alert">
    <ErrorText error={error} />
  </div>
);

/** Says what still leaves it out after that: somebody may have changed the job meanwhile. */
export async function setLeftOut(
  id: number,
  path: string,
  out: boolean,
  { platform }: Device,
): Promise<Answer<ReturnType<typeof leftOut>>> {
  let still: ReturnType<typeof leftOut> = null;
  const answer = await changeLatest(id, (job) => {
    const others = job.excludes.filter((pattern) => !samePattern(pattern, path, platform));
    const next = { ...job, excludes: out ? [...others, path] : others };
    still = leftOut(path, next, platform);
    return next;
  });
  return answer.ok ? { ok: true, value: still } : answer;
}

interface LargeListProps {
  folders: LargeFolders;
  owner: Owner;
  sending: boolean;
  change: (item: LargeItem, out: boolean) => Promise<void>;
}

function LargeList({ folders, owner: { job, device }, sending, change }: LargeListProps) {
  const { platform } = device;
  const most = Math.max(1, folders.items[0]?.bytes ?? 0);
  return (
    <ul className="large">
      {folders.items.map((item) => {
        const name = shownPath(lastName(item.path), platform);
        const out = leftOut(item.path, job, platform);
        // The newest backup can be older than the choice of folders.
        const isGone = !isInJob(item.path, job, platform);
        // What the job is about is taken out of the job itself.
        const isSource = job.paths.includes(item.path);
        const can = patternFor(item.path) !== null;
        return (
          <li key={item.path} data-out={out !== null || isGone || undefined}>
            <Icon name={item.isFolder ? "folder" : "file"} />
            <div className="large-what">
              {item.isFolder ? (
                <Link to={largeAddress(job.id, item.path)}>{name}</Link>
              ) : (
                <span>{name}</span>
              )}
              <span className="large-bar" aria-hidden="true">
                <span style={{ inlineSize: `${String((item.bytes / most) * 100)}%` }} />
              </span>
              <small>
                <strong>{bytes(item.bytes)}</strong>
                {item.isFolder && `, ${text("browse.files.some", { count: count(item.files) })}`}
              </small>
              {(out === "itself" || isGone) && <small>{text("large.out")}</small>}
              {out === "above" && <small>{text("large.above")}</small>}
              {out === "pattern" && <small>{text("large.pattern")}</small>}
              {!can && !isSource && !isGone && out === null && <small>{text("large.sign")}</small>}
            </div>
            {out === "pattern" && (
              <Link
                to={`/jobs/${String(job.id)}/edit`}
                className="button quiet"
                label={`${text("large.pattern.edit")}: ${name}`}
              >
                {text("large.pattern.edit")}
              </Link>
            )}
            {!isSource && !isGone && can && (out === null || out === "itself") && (
              <button
                type="button"
                className="quiet"
                aria-disabled={sending}
                aria-label={text(
                  out === "itself" ? "large.take_in.named" : "large.leave_out.named",
                  { name },
                )}
                onClick={() => void change(item, out === null)}
              >
                {text(out === "itself" ? "large.take_in" : "large.leave_out")}
              </button>
            )}
          </li>
        );
      })}
    </ul>
  );
}
