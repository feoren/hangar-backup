// The way into the backups for whoever would rather look than search.

import { ago } from "./format";
import { Icon } from "./Icon";
import { newestOf } from "./newest";
import { useEverything } from "./Overview";
import { Link, snapshotAddress } from "./router";
import { text } from "./text";
import { Waiting } from "./ui";

/** Of one computer, or of all of them with their names. */
export function NewestBackups({ device }: { device?: number }) {
  const { value, error } = useEverything();
  if (!value) return error && <Waiting error={error} />;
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
              {newest.map(({ job, name, run }) => (
                <li key={job}>
                  <Link to={run ? snapshotAddress(run.id, null) : `/jobs/${String(job)}`}>
                    <Icon name="folder" />
                    <span>{name}</span>
                    <small>
                      {run ? ago(run.startedAt, value.nowMs) : text("browse.newest.other")}
                    </small>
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
