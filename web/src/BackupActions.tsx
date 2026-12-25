// What can be done with backups wherever they stand: keep one under a name, let it go, delete some.

import { useEffect, useState, type SubmitEvent } from "react";

import {
  keepSnapshot,
  letSnapshotGo,
  MAX_DELETIONS,
  removeSnapshots,
  type Answer,
  type Deletion,
  type Run,
} from "./api";
import { count, date, dateTime } from "./format";
import { Icon } from "./Icon";
import { ExportDialog } from "./ExportDialog";
import { useRights } from "./rights";
import { changesAddress, navigate } from "./router";
import { whatIsLeft, type Left } from "./remaining";
import { text } from "./text";
import { Confirm, Dialog, ErrorText, Field, MoreMenu, useSending } from "./ui";
import { MAX_KEEP_CHARS } from "./wire";

/** What a backup is after something was done with it. */
export type Change = { id: number; deleted: true } | { id: number; kept: string | null };

/** Applies a change to a run that was read before it. */
export function changed(run: Run, change: Change): Run {
  if (run.id !== change.id) return run;
  if ("deleted" in change) return { ...run, restorable: false };
  const next = { ...run };
  if (change.kept === null) delete next.kept;
  else next.kept = change.kept;
  return next;
}

/** Whether the lock period still forbids to delete it. */
export const isLocked = ({ lockedUntil }: Run, nowMs: number) =>
  lockedUntil !== undefined && lockedUntil * 1000 > nowMs;

/** From when on it can be deleted, as it is shown. */
export const lockedUntil = (run: Run) => dateTime((run.lockedUntil ?? 0) * 1000);

interface BackupMenuProps {
  run: Run;
  nowMs: number;
  changed: (changes: Change[]) => void;
}

/** The three dots beside a backup. */
export function BackupMenu({ run, nowMs, changed }: BackupMenuProps) {
  const { manage } = useRights();
  const [open, setOpen] = useState<"keep" | "let_go" | "delete" | "export" | null>(null);
  const close = () => {
    setOpen(null);
  };
  const when = dateTime(run.startedAt * 1000);
  const kept = run.kept;
  const locked = isLocked(run, nowMs);
  // Whoever may only look can compare, and an image has no files to compare.
  if (!manage && run.image) return null;
  return (
    <>
      <MoreMenu label={text("backup.more", { when })}>
        {!run.image && (
          <button
            type="button"
            className="plain"
            onClick={() => {
              navigate(changesAddress(run.id, null));
            }}
          >
            {text("changes.open")}
          </button>
        )}
        {manage && !run.image && run.restorable && (
          <button
            type="button"
            className="plain"
            onClick={() => {
              setOpen("export");
            }}
          >
            {text("export")}
          </button>
        )}
        {manage && (
          <button
            type="button"
            className="plain"
            onClick={() => {
              setOpen("keep");
            }}
          >
            {text(kept === undefined ? "keep.start" : "keep.rename")}
          </button>
        )}
        {manage &&
          (kept === undefined ? (
            <button
              type="button"
              className="plain danger-text"
              // It can still be reached, so that it can say why.
              aria-disabled={locked || undefined}
              onClick={(event) => {
                if (locked) event.stopPropagation();
                else setOpen("delete");
              }}
            >
              {text("backup.remove")}
              {locked && <small>{text("lock.why", { when: lockedUntil(run) })}</small>}
            </button>
          ) : (
            <button
              type="button"
              className="plain"
              onClick={() => {
                setOpen("let_go");
              }}
            >
              {text("keep.end")}
            </button>
          ))}
      </MoreMenu>
      {open === "export" && <ExportDialog snapshot={run.id} path={null} close={close} />}
      {open === "keep" && (
        <Keep
          run={run}
          close={close}
          done={(label) => {
            close();
            changed([{ id: run.id, kept: label }]);
          }}
        />
      )}
      {open === "let_go" && (
        <Confirm
          title={text("keep.end")}
          action={text("keep.end")}
          request={() => letSnapshotGo(run.id)}
          done={() => {
            close();
            changed([{ id: run.id, kept: null }]);
          }}
          close={close}
        >
          {text("keep.end.text")}
        </Confirm>
      )}
      {open === "delete" && <DeleteBackups runs={[run]} close={close} changed={changed} />}
    </>
  );
}

/** The name a backup is kept under, wherever the backup stands. */
export function KeptMark({ label }: { label: string }) {
  return (
    <span className="kept">
      <Icon name="keep" />
      <span>
        <span className="unseen">{text("keep.mark")}: </span>
        {label}
      </span>
    </span>
  );
}

/** Until when nobody can delete a backup, wherever the backup stands. */
export function LockedMark({ run, nowMs }: { run: Run; nowMs: number }) {
  if (!run.restorable || !isLocked(run, nowMs)) return null;
  return (
    <span className="kept">
      <Icon name="lock" />
      <span>{text("lock.mark", { when: date((run.lockedUntil ?? 0) * 1000) })}</span>
    </span>
  );
}

interface KeepProps {
  run: Run;
  close: () => void;
  done: (label: string) => void;
}

function Keep({ run, close, done }: KeepProps) {
  const [label, setLabel] = useState(run.kept ?? "");
  const { sending, error, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => keepSnapshot(run.id, label.trim()));
    if (answer?.ok) done(label.trim());
  };
  return (
    <Dialog title={text(run.kept === undefined ? "keep.start" : "keep.rename")} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        {run.kept === undefined && <p>{text("keep.text")}</p>}
        <Field
          label={text("name")}
          hint={text("keep.name.hint")}
          value={label}
          change={setLabel}
          maxLength={MAX_KEEP_CHARS}
          required
          autoFocus
        />
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || label.trim() === ""}>
            {text(run.kept === undefined ? "keep.submit" : "save")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** All of them, in as many requests as the server takes. `answered` hears of each part at once:
 * what went before an error stays gone. */
async function removeAll(
  ids: number[],
  answered: (part: Deletion) => void,
): Promise<Answer<unknown>> {
  for (let from = 0; from < ids.length; from += MAX_DELETIONS) {
    const answer = await removeSnapshots(ids.slice(from, from + MAX_DELETIONS));
    if (!answer.ok) return answer;
    answered(answer.value);
  }
  return { ok: true, value: undefined };
}

const NOTHING_YET: Deletion = { deleted: [], refused: [] };

interface DeleteBackupsProps {
  runs: Run[];
  close: () => void;
  changed: (changes: Change[]) => void;
}

/** Asks before backups go, and says what their jobs are left with. */
export function DeleteBackups({ runs, close, changed }: DeleteBackupsProps) {
  const groups = [...new Set(runs.map(({ jobId }) => jobId))].map((jobId) =>
    runs.filter((run) => run.jobId === jobId),
  );
  // What was chosen when the dialog opened: the list behind it may change, the question may not.
  const [asked] = useState(groups);
  const [left, setLeft] = useState<(Left | null)[]>();
  /** What the server answered so far, also when it stopped halfway. */
  const [result, setResult] = useState(NOTHING_YET);
  const [ended, setEnded] = useState(false);
  const { sending, error, until, send } = useSending();
  // Counts up to look again after it failed.
  const [look, setLook] = useState(0);
  useEffect(() => {
    let current = true;
    void Promise.all(asked.map(whatIsLeft)).then((answers) => {
      if (current) setLeft(answers);
    });
    return () => {
      current = false;
    };
  }, [asked, look]);
  const all = asked.flat();
  const settled = new Set([...result.deleted, ...result.refused.map(({ id }) => id)]);
  const rest = all.filter(({ id }) => !settled.has(id));
  const single = rest.length === 1;
  const unknown = left?.includes(null) ?? false;

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const now: Deletion = { deleted: [], refused: [] };
    const answer = await send(() =>
      removeAll(
        rest.map(({ id }) => id),
        (part) => {
          now.deleted.push(...part.deleted);
          now.refused.push(...part.refused);
        },
      ),
    );
    const refused = [...result.refused, ...now.refused];
    setResult({ deleted: [...result.deleted, ...now.deleted], refused });
    if (now.deleted.length > 0) changed(now.deleted.map((id) => ({ id, deleted: true })));
    if (!answer?.ok) return;
    if (refused.length > 0) setEnded(true);
    else close();
  };

  if (ended) return <Refused runs={all} result={result} close={close} />;
  return (
    <Dialog
      title={single ? text("backup.remove") : text("delete.several", { count: rest.length })}
      close={close}
    >
      <form onSubmit={(event) => void submit(event)}>
        <ul className="losses">
          {asked.map((group, index) => (
            <Loss
              key={group[0]?.jobId}
              group={group.filter((run) => rest.includes(run))}
              left={left?.[index] ?? null}
            />
          ))}
        </ul>
        <p>{text(single ? "backup.remove.lost" : "delete.lost")}</p>
        <div role="alert">
          {unknown && <p className="error">{text("delete.unknown")}</p>}
          <ErrorText error={error} until={until} />
          {error && settled.size > 0 && (
            <p>
              {text("delete.done", { count: count(result.deleted.length) })}
              <br />
              {text("delete.rest", { count: count(rest.length) })}
            </p>
          )}
        </div>
        {unknown && (
          <div className="actions at-start">
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setLeft(undefined);
                setLook(look + 1);
              }}
            >
              {text("retry")}
            </button>
          </div>
        )}
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text(settled.size > 0 ? "close" : "cancel")}
          </button>
          {/* Not before it is known what is left. */}
          <button
            type="submit"
            className="danger"
            disabled={sending || left === undefined || unknown}
          >
            {text(sending ? "delete.running" : "delete.submit")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** What one job loses. */
function Loss({ group, left }: { group: Run[]; left: Left | null }) {
  const times = group.map(({ startedAt }) => startedAt * 1000);
  const first = group[0];
  if (!first) return null;
  const { jobName: job, deviceName } = first;
  const [from, to] = [dateTime(Math.min(...times)), dateTime(Math.max(...times))];
  return (
    <li>
      <strong>{job}</strong>
      <small>
        {deviceName}
        <br />
        {from === to ? from : text("delete.range", { count: count(group.length), from, to })}
      </small>
      {left === "nothing" && <p className="notice">{text("delete.last", { job })}</p>}
      {left === "no_full" && <p className="notice">{text("delete.last_full", { job })}</p>}
    </li>
  );
}

interface RefusedProps {
  runs: Run[];
  result: Deletion;
  close: () => void;
}

/** Some stayed: which, and why. */
function Refused({ runs, result, close }: RefusedProps) {
  return (
    <Dialog title={text("delete.refused", { count: count(result.refused.length) })} close={close}>
      <p role="status">{text("delete.done", { count: count(result.deleted.length) })}</p>
      <ul className="losses">
        {result.refused.map(({ id, reason }) => {
          const run = runs.find((one) => one.id === id);
          return (
            <li key={id}>
              <strong>{run && `${run.jobName}, ${dateTime(run.startedAt * 1000)}`}</strong>
              <small>{text(`delete.why.${reason}`)}</small>
            </li>
          );
        })}
      </ul>
      <div className="actions">
        <button type="button" onClick={close}>
          {text("close")}
        </button>
      </div>
    </Dialog>
  );
}
