// The way into the backups for whoever would rather look than search.

import type { Device } from "./api";
import { ago } from "./format";
import { Icon } from "./Icon";
import { newestRestorable } from "./JobRow";
import { useEverything, type Everything } from "./Overview";
import { Link, snapshotAddress } from "./router";
import { text } from "./text";

interface Newest {
  job: number;
  name: string;
  snapshot: number;
  startedAt: number;
}

/** The newest backup of each job of a computer that files can be taken from. */
function newestOf(device: Device, { jobs, overview }: Everything): Newest[] {
  const runs = [...overview.latest, ...overview.history];
  return jobs.flatMap(({ id, name, deviceId, image }) => {
    // The files of an image are behind its partitions and its ways back, on its own page.
    if (deviceId !== device.id || image) return [];
    const snapshot = newestRestorable(runs.filter(({ jobId }) => jobId === id));
    const run = runs.find((one) => one.id === snapshot);
    return run ? [{ job: id, name, snapshot: run.id, startedAt: run.startedAt }] : [];
  });
}

/** Of one computer, or of all of them with their names. */
export function NewestBackups({ device }: { device?: number }) {
  const { value } = useEverything();
  if (!value) return null;
  const groups = value.devices
    .filter(({ id }) => device === undefined || id === device)
    .map((one) => ({ device: one, newest: newestOf(one, value) }))
    .filter(({ newest }) => newest.length > 0);
  if (groups.length === 0) return null;
  return (
    <section className="card newest" aria-labelledby="newest">
      <header>
        <h2 id="newest">{text("browse.newest")}</h2>
        <p className="muted">{text("browse.newest.hint")}</p>
      </header>
      <div className="newest-groups">
        {groups.map(({ device: one, newest }) => (
          <div key={one.id}>
            {device === undefined && (
              <h3>
                <Icon name="computer" />
                {one.name}
              </h3>
            )}
            <ul>
              {newest.map(({ job, name, snapshot, startedAt }) => (
                <li key={job}>
                  <Link to={snapshotAddress(snapshot, null)}>
                    <Icon name="folder" />
                    <span>{name}</span>
                    <small>{ago(startedAt, value.nowMs)}</small>
                  </Link>
                </li>
              ))}
            </ul>
          </div>
        ))}
      </div>
    </section>
  );
}
