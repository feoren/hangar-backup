import { useCallback, useEffect, useRef, useState } from "react";

import { fetchDevices, type Device, type ErrorCode } from "./api";
import { serverNow } from "./calendar";
import { FolderPicker } from "./FolderPicker";
import { ago, bytes, dateTime } from "./format";
import { Icon } from "./Icon";
import {
  fetchCover,
  keepAll,
  toKeep,
  verdictOf,
  type Cover,
  type CoveringBackup,
  type Verdict,
} from "./measure";
import { lastName, shownPath } from "./paths";
import { coverAddress, Link, navigate, newJobAddress } from "./router";
import { text } from "./text";
import { Done, ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { MAX_KEEP_CHARS } from "./wire";

const REFRESH_MS = 10_000;

interface CoverPageProps {
  id: number;
  /** The folder somebody wants to delete, once it is chosen. */
  path: string | null;
}

/** Whether all of a folder is backed up, for whoever wants to delete it from the computer. */
export function CoverPage({ id, path }: CoverPageProps) {
  const { value: devices, error, reload } = useLoaded(fetchDevices, REFRESH_MS);
  const [picking, setPicking] = useState(false);
  // Counts up to look again at the same folder.
  const [round, setRound] = useState(0);
  if (!devices) return <Waiting error={error} retry={reload} />;
  const device = devices.find((known) => known.id === id);
  if (!device || device.detached) return <Waiting error="not_found" />;
  const { platform, online, canMeasure } = device;
  return (
    <>
      <PageTitle title={text("cover")} />
      <p className="muted subtitle">
        <Icon name="computer" />
        <Link to={`/devices/${String(id)}`}>{device.name}</Link>
      </p>
      <section className="card step">
        <p>{text("cover.what")}</p>
        {path !== null && (
          <p className="cover-folder">
            <Icon name="folder" />
            <code>{shownPath(path, platform)}</code>
          </p>
        )}
        {!canMeasure ? (
          <p className="notice">{text("limits.unsupported")}</p>
        ) : !online ? (
          <p className="notice">{text("cover.offline")}</p>
        ) : null}
        {canMeasure && (
          <button
            type="button"
            className={path === null ? undefined : "quiet"}
            disabled={!online}
            onClick={() => {
              setPicking(true);
            }}
          >
            <Icon name="folder" />
            {text(path === null ? "cover.choose" : "cover.other")}
          </button>
        )}
      </section>
      {canMeasure && path !== null && (
        <Look
          key={`${path} ${String(round)}`}
          device={device}
          path={path}
          again={() => {
            setRound(round + 1);
          }}
        />
      )}
      {picking && (
        <FolderPicker
          device={device}
          title={text("cover.choose")}
          several={false}
          chosen={path === null ? [] : [path]}
          done={([picked]) => {
            setPicking(false);
            if (picked === undefined) return;
            // A reload looks at the same folder again.
            navigate(coverAddress(id, picked), "replace");
            setRound(round + 1);
          }}
          close={() => {
            setPicking(false);
          }}
        />
      )}
    </>
  );
}

interface LookProps {
  device: Device;
  path: string;
  again: () => void;
}

/** Asks the computer once and says what it found. */
function Look({ device, path, again }: LookProps) {
  const { id, online } = device;
  const [answer, setAnswer] = useState<Cover | null>(null);
  const [error, setError] = useState<ErrorCode | null>(null);
  const asked = useRef(false);
  const part = useRef(true);
  useEffect(() => {
    part.current = true;
    return () => {
      part.current = false;
    };
  }, []);
  useEffect(() => {
    // A computer that comes back is asked then, and nobody twice.
    if (!online || asked.current) return;
    asked.current = true;
    void fetchCover(id, path).then((said) => {
      if (!part.current) return;
      if (said.ok) setAnswer(said.value);
      else setError(said.error);
    });
  }, [id, path, online]);
  const kept = useCallback((backup: number) => {
    setAnswer(
      (before) =>
        before && {
          ...before,
          backups: before.backups.map((one) => (one.id === backup ? { ...one, kept: true } : one)),
        },
    );
  }, []);
  if (error !== null) {
    return (
      <section className="card step" role="alert">
        {error === "unsupported" ? (
          <p className="error">{text("limits.unsupported")}</p>
        ) : (
          <ErrorText error={error} />
        )}
        <button type="button" className="quiet" onClick={again}>
          {text("cover.again")}
        </button>
      </section>
    );
  }
  if (answer === null) {
    return (
      online && (
        <p className="muted waiting" role="status">
          <span className="pulse" aria-hidden="true" />
          {text("cover.running")}
        </p>
      )
    );
  }
  return <Result device={device} path={path} answer={answer} kept={kept} again={again} />;
}

const HEAD = {
  all: "cover.all",
  missing: "cover.missing",
  unsure: "cover.unsure",
  empty: "cover.empty",
} as const satisfies Record<Verdict, string>;

const SIGN = { all: "check", missing: "warning", unsure: "warning", empty: "folder" } as const;

interface ResultProps extends LookProps {
  answer: Cover;
  kept: (backup: number) => void;
}

function Result({ device, path, answer, kept, again }: ResultProps) {
  const { platform } = device;
  const verdict = verdictOf(answer);
  const { files, covered, uncovered, unreadable, partial, backups } = answer;
  const more = Math.max(0, files - covered - uncovered.length);
  const damaged = backups.filter((backup) => backup.damaged);
  return (
    <section className="card step cover" data-verdict={verdict} aria-labelledby="cover-result">
      <h2 id="cover-result" role="status">
        <Icon name={SIGN[verdict]} />
        {text(HEAD[verdict])}
      </h2>
      {verdict !== "empty" && (
        <p>
          {text(partial ? "cover.count.least" : "cover.count", {
            covered,
            files,
            size: bytes(answer.bytes),
          })}
        </p>
      )}
      {verdict === "missing" && <p>{text("cover.missing.next")}</p>}
      {verdict === "unsure" && <p>{text("cover.unsure.next")}</p>}
      {partial && <p className="muted">{text("cover.partial")}</p>}
      {unreadable > 0 && <p className="muted">{text("cover.unreadable", { count: unreadable })}</p>}
      {damaged.length > 0 && (
        <p className="notice">
          {text("cover.damaged", { jobs: [...new Set(damaged.map(nameOf))].join(", ") })}
        </p>
      )}
      {uncovered.length > 0 && (
        <div className="cover-list">
          <h3>{text(partial ? "cover.list.sofar" : "cover.list")}</h3>
          <ul className="paths" tabIndex={0} aria-label={text("cover.list")}>
            {uncovered.map((one) => (
              <li key={one.path}>
                <code>{shownPath(one.path, platform)}</code>
                <small>
                  {text(`cover.why.${one.why}`)}
                  {one.why !== "unreadable" && `, ${bytes(one.size)}`}
                </small>
              </li>
            ))}
          </ul>
          {more > 0 && <p className="muted">{text("cover.more", { count: more })}</p>}
        </div>
      )}
      {verdict === "all" && <Keep path={path} answer={answer} kept={kept} device={device} />}
      <p className="muted">{text("cover.how")}</p>
      <div className="actions at-start">
        {verdict === "missing" && (
          <Link to={newJobAddress(device.id, [path])} className="button">
            {text("cover.back_up")}
          </Link>
        )}
        <button type="button" className="quiet" onClick={again}>
          {text("cover.again")}
        </button>
      </div>
    </section>
  );
}

const nameOf = ({ jobName }: CoveringBackup) => jobName;

interface KeepProps extends Omit<LookProps, "again"> {
  answer: Cover;
  kept: (backup: number) => void;
}

/** The last step before deleting: afterwards no newer backup has the files, and the rule of the job
 * would delete the ones that do. */
function Keep({ device, path, answer, kept }: KeepProps) {
  const { sending, error, until, send } = useSending();
  const [pressed, setPressed] = useState(false);
  const open = toKeep(answer);
  const good = answer.backups.filter(({ damaged }) => !damaged);
  const label = Array.from(
    text("cover.label", { folder: shownPath(lastName(path), device.platform) }),
  )
    .slice(0, MAX_KEEP_CHARS)
    .join("");
  return (
    <div className="cover-keep">
      <h3>{text("cover.in")}</h3>
      <ul className="cover-backups">
        {good.map((backup) => (
          <li key={backup.id}>
            <Link to={`/runs/${String(backup.id)}`}>{backup.jobName}</Link>{" "}
            <small title={dateTime(backup.backedUpAt * 1000)}>
              {ago(backup.backedUpAt, serverNow())}
            </small>
            {backup.kept && (
              <span className="kept">
                <Icon name="keep" />
                <span>{text("keep.mark")}</span>
              </span>
            )}
          </li>
        ))}
      </ul>
      {open.length === 0 ? (
        <Done focused={pressed}>{text("cover.kept")}</Done>
      ) : (
        <>
          <p>{text("cover.keep.why")}</p>
          <button
            type="button"
            disabled={sending}
            onClick={() => {
              setPressed(true);
              void send(() => keepAll(open, label, kept));
            }}
          >
            <Icon name="keep" />
            {text("cover.keep")}
          </button>
        </>
      )}
      <div role="alert">
        <ErrorText error={error} until={until} />
      </div>
    </div>
  );
}
