import { useCallback, useState, type ReactNode } from "react";

import {
  cancelCommand,
  fetchCommand,
  fetchRestore,
  fetchRun,
  type Answer,
  type CommandResult,
  type Restore,
  type RestoreProgress,
  type Warning,
} from "./api";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime } from "./format";
import { REFRESH_MS } from "./Overview";
import { shownPath } from "./paths";
import { Why } from "./reason";
import { Link, snapshotAddress } from "./router";
import { StateIcon, Warnings } from "./RunParts";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** How a restore went. The server keeps the answer for a week. */
export function RestorePage({ id }: { id: number }) {
  const [over, setOver] = useState(false);
  // Once there is an answer, it does not change any more: no more asking.
  const every = over ? null : REFRESH_MS;
  const load = useCallback(
    () =>
      fetchCommand(id).then((answer) => {
        if (answer.ok && answer.value.result !== null) setOver(true);
        return answer;
      }),
    [id],
  );
  const { value, error, reload } = useLoaded(load, every);
  // What it restores and how far it is; without it the result is just as clear.
  const loadEntry = useCallback(() => fetchRestore(id), [id]);
  const { value: entry } = useLoaded(loadEntry, every);
  // Whether it writes an image back: that has no files to count, only its size.
  const snapshotId = entry?.snapshotId ?? null;
  const loadImage = useCallback(
    async (): Promise<Answer<boolean>> =>
      snapshotId === null
        ? { ok: true, value: false }
        : fetchRun(snapshotId).then((run) =>
            run.ok ? { ok: true, value: run.value.image === true } : run,
          ),
    [snapshotId],
  );
  const { value: image = false } = useLoaded(loadImage, null);
  const cancelling = useSending();
  if (!value) return <Waiting error={error} />;
  const { result } = value;
  return (
    <>
      <PageTitle title={text("restore")} />
      {entry && <Context entry={entry} />}
      {error && <Waiting error={error} />}
      <section className="card outcome" data-state={result === null ? "running" : shown(result)}>
        {/* Always there, so the change from running to the result is read out. */}
        <div role="status">
          {result === null ? (
            <Headline
              state="running"
              title={text(entry?.progress ? "state.running" : "restore.open")}
            >
              <p className="muted">{text(image ? "image.running" : "restore.running")}</p>
            </Headline>
          ) : (
            <Result result={result} image={image} />
          )}
        </div>
        {result === null && entry?.progress && <Progress progress={entry.progress} image={image} />}
        {result === null && (
          <div className="actions">
            <button
              type="button"
              className="quiet"
              disabled={cancelling.sending}
              onClick={() => void cancelling.send(() => cancelCommand(id)).then(reload)}
            >
              {text("cancel")}
            </button>
          </div>
        )}
        <ErrorText error={cancelling.error} />
      </section>
      {(result?.result === "failed" || result?.result === "restored") && (
        <Problems warnings={result.warnings} />
      )}
      {result?.result === "restored" && (
        <section className="card">
          {image ? (
            <dl className="facts">
              <div>
                <dt>{text("stats.size")}</dt>
                <dd>{bytes(result.bytes)}</dd>
              </div>
            </dl>
          ) : (
            <Figures files={result.files} size={result.bytes} kept={result.kept} />
          )}
        </section>
      )}
      {entry && (
        <p>
          <Link to={snapshotAddress(entry.snapshotId, null)} className="button quiet">
            <FileIcon name="older" />
            {text("restore.back")}
          </Link>
        </p>
      )}
    </>
  );
}

function Context({ entry }: { entry: Restore }) {
  return (
    <p className="muted">
      {text("restore.source", { job: entry.jobName, when: dateTime(entry.snapshotAt * 1000) })},{" "}
      {text("restore.on", { device: entry.deviceName })}
    </p>
  );
}

/** Done of all there is to do; without a total only the count so far, never a guessed bar. */
function Progress({ progress, image }: { progress: RestoreProgress; image: boolean }) {
  const done = progress.files + progress.kept + progress.failed;
  const { totalFiles } = progress;
  const size = bytes(progress.bytes);
  if (image) {
    return (
      <div className="restore-progress">
        <p className="muted">{text("image.progress", { size })}</p>
      </div>
    );
  }
  return (
    <div className="restore-progress">
      {totalFiles !== null && totalFiles > 0 && (
        <progress
          value={Math.min(done, totalFiles)}
          max={totalFiles}
          aria-label={text("restore")}
        />
      )}
      <p className="muted">
        {totalFiles === null
          ? text("restore.progress.count", { done: count(done), size })
          : text("restore.progress.of", { done: count(done), total: count(totalFiles), size })}
      </p>
    </div>
  );
}

type Outcome = "succeeded" | "warnings" | "failed" | "cancelled";

function shown(result: CommandResult): Outcome {
  switch (result.result) {
    case "done":
      return "succeeded";
    case "failed":
      return "failed";
    case "cancelled":
      return "cancelled";
    case "restored":
      return result.failed > 0 ? "warnings" : "succeeded";
  }
}

interface HeadlineProps {
  state: Outcome | "running";
  title: string;
  children?: ReactNode;
}

function Headline({ state, title, children }: HeadlineProps) {
  return (
    <div className="outcome-head">
      <span className="outcome-mark state" data-state={state}>
        <StateIcon state={state} size={28} />
      </span>
      <div>
        <h2>{title}</h2>
        {children}
      </div>
    </div>
  );
}

/** What went wrong comes first: it is what somebody has to do something about. */
function Result({ result, image }: { result: CommandResult; image: boolean }) {
  switch (result.result) {
    case "done":
      return <Headline state="succeeded" title={text("restore.done")} />;
    case "cancelled":
      return (
        <Headline state="cancelled" title={text("restore.cancelled")}>
          <p className="muted">{text(image ? "image.cancelled" : "restore.cancelled.hint")}</p>
        </Headline>
      );
    case "failed":
      return (
        <Headline state="failed" title={text("restore.failed")}>
          <p className="notice">
            <Why reason={result.reason} message={result.message} />
          </p>
        </Headline>
      );
    case "restored":
      // The agent read every block back and compared it before it gave the file its name.
      if (image) return <Headline state="succeeded" title={text("image.restored")} />;
      if (result.failed > 0) {
        return (
          <Headline
            state="warnings"
            title={text("restore.some_failed", { count: count(result.failed) })}
          />
        );
      }
      return result.kept > 0 ? (
        <Headline state="succeeded" title={text("restore.done.kept")}>
          <p className="muted">{text("restore.kept.hint", { count: count(result.kept) })}</p>
        </Headline>
      ) : (
        <Headline state="succeeded" title={text("restore.done")} />
      );
  }
}

function Figures({ files, size, kept }: { files: number; size: number; kept: number }) {
  return (
    <dl className="facts">
      <div>
        <dt>{text("restore.files")}</dt>
        <dd>{count(files)}</dd>
      </div>
      <div>
        <dt>{text("stats.size")}</dt>
        <dd>{bytes(size)}</dd>
      </div>
      <div>
        <dt>{text("restore.kept")}</dt>
        <dd>{count(kept)}</dd>
      </div>
    </dl>
  );
}

/** The answer does not say what the device runs, but only paths of Windows start like this. */
const ownPath = (path: string) =>
  shownPath(path, /^([A-Za-z]:|\/\/)/.test(path) ? "windows" : "linux");

function Problems({ warnings }: { warnings: Warning[] }) {
  if (warnings.length === 0) return null;
  return (
    <section>
      <h2>{text("problems")}</h2>
      <Warnings warnings={warnings} shown={ownPath} />
    </section>
  );
}
