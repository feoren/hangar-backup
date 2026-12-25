// Quiet gaps: jobs whose backups end well and yet may no longer hold what they should.

import { dismissConcern, type Concern, type Job } from "./api";
import { date } from "./format";
import { Icon } from "./Icon";
import type { Everything } from "./Overview";
import { shownPath } from "./paths";
import { useRights } from "./rights";
import { Link, snapshotAddress } from "./router";
import { text } from "./text";
import { ErrorText, useSending } from "./ui";

interface ConcernsProps {
  all: Everything;
  reload: () => Promise<void>;
  /** Only the ones of these jobs, on their own page. */
  jobs?: Job[];
}

export function Concerns({ all, reload, jobs }: ConcernsProps) {
  return all.overview.concerns
    .filter(({ jobId }) => jobs === undefined || jobs.some(({ id }) => id === jobId))
    .map((concern) => (
      <OneConcern
        key={concern.id}
        concern={concern}
        all={all}
        reload={reload}
        // The page of the job is where somebody is already, or it is right below.
        withJob={jobs === undefined}
      />
    ));
}

/** The backup to look into: of an empty folder the last one that still has its files. */
function backupFor({ overview }: Everything, { jobId, what, at }: Concern): number | undefined {
  const there = [...overview.history, ...overview.latest]
    .filter((run) => run.jobId === jobId && run.restorable)
    .sort((one, other) => other.startedAt - one.startedAt);
  const before = what === "folder_empty" && there.find((run) => run.startedAt < at);
  return (before || there[0])?.id;
}

interface OneConcernProps {
  concern: Concern;
  all: Everything;
  reload: () => Promise<void>;
  withJob: boolean;
}

function OneConcern({ concern, all, reload, withJob }: OneConcernProps) {
  const { manage } = useRights();
  const { sending, error, send } = useSending();
  const { id, jobId, at, what, path } = concern;
  const job = all.jobs.find((one) => one.id === jobId);
  const device = all.devices.find((one) => one.id === job?.deviceId);
  const names = [job?.name, device?.name].filter((name) => name !== undefined);
  const snapshot = backupFor(all, concern);
  const title = `concern-${String(id)}`;
  const values = {
    when: date(at * 1000),
    path: path === null ? "" : shownPath(path, device?.platform ?? "linux"),
  };
  return (
    <section className="card alarm" aria-labelledby={title}>
      <Icon name={what === "folder_empty" ? "folder" : "calendar"} />
      <div>
        <h2 id={title}>{text(`concern.${what}`)}</h2>
        <p className="muted">{names.join(", ")}</p>
        <p>
          {what === "folder_empty"
            ? text("concern.folder_empty.text", values)
            : text("concern.nothing_new.text", { when: values.when })}
        </p>
        <p>{text(`concern.${what}.advice`)}</p>
        <div className="actions at-start">
          {snapshot !== undefined && (
            <Link to={snapshotAddress(snapshot, path)} className="button">
              {text("concern.open")}
            </Link>
          )}
          {withJob && job && (
            <Link to={`/jobs/${String(jobId)}`} className="button quiet">
              {text("concern.job")}
            </Link>
          )}
          {manage && (
            <button
              type="button"
              className="quiet"
              disabled={sending}
              onClick={() => void send(() => dismissConcern(id)).then(reload)}
            >
              {text("concern.dismiss")}
            </button>
          )}
        </div>
        <div role="alert">
          <ErrorText error={error} />
        </div>
      </div>
    </section>
  );
}
