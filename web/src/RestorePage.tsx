import { useCallback } from "react";

import { cancelCommand, fetchCommand, type CommandResult, type Warning } from "./api";
import { bytes, count } from "./format";
import { REFRESH_MS } from "./Overview";
import { plain } from "./paths";
import { Warnings } from "./RunParts";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** How a restore went. The server keeps the answer for a week. */
export function RestorePage({ id }: { id: number }) {
  const load = useCallback(() => fetchCommand(id), [id]);
  const { value, error, reload } = useLoaded(load, REFRESH_MS);
  const cancelling = useSending();
  if (!value) return <Waiting error={error} />;
  const { result } = value;
  return (
    <>
      <PageTitle title={text("restore")} />
      {error && <Waiting error={error} />}
      {result === null ? (
        <section className="progress">
          <progress aria-label={text("restore")} />
          <p role="status">{text("restore.running")}</p>
          <button
            type="button"
            className="quiet"
            disabled={cancelling.sending}
            onClick={() => void cancelling.send(() => cancelCommand(id)).then(reload)}
          >
            {text("cancel")}
          </button>
          <ErrorText error={cancelling.error} />
        </section>
      ) : (
        <Result result={result} />
      )}
    </>
  );
}

/** What went wrong comes first: it is what somebody has to do something about. */
function Result({ result }: { result: CommandResult }) {
  switch (result.result) {
    case "done":
      return null;
    case "failed":
      return (
        <section>
          <p role="status" className="error">
            {text("restore.failed")}
          </p>
          <p className="notice">{plain(result.message)}</p>
          <Problems warnings={result.warnings} />
        </section>
      );
    case "restored":
      return (
        <section>
          <p role="status" className={result.failed > 0 ? "error" : undefined}>
            {result.failed > 0
              ? text("restore.some_failed", { count: count(result.failed) })
              : text(result.kept > 0 ? "restore.done.kept" : "restore.done")}
          </p>
          <Problems warnings={result.warnings} />
          <dl className="facts">
            <div>
              <dt>{text("restore.files")}</dt>
              <dd>{count(result.files)}</dd>
            </div>
            <div>
              <dt>{text("stats.size")}</dt>
              <dd>{bytes(result.bytes)}</dd>
            </div>
            <div>
              <dt>{text("restore.kept")}</dt>
              <dd>{count(result.kept)}</dd>
            </div>
          </dl>
        </section>
      );
  }
}

function Problems({ warnings }: { warnings: Warning[] }) {
  if (warnings.length === 0) return null;
  return (
    <>
      <h2>{text("problems")}</h2>
      <Warnings warnings={warnings} shown={plain} />
    </>
  );
}
