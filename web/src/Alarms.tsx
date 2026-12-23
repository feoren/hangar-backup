import { dismissAlarm, type Alarm, type Job } from "./api";
import { count, dateTime } from "./format";
import { Icon } from "./Icon";
import type { Everything } from "./Overview";
import { changesAddress, Link, snapshotAddress } from "./router";
import { text } from "./text";
import { ErrorText, useSending } from "./ui";

interface AlarmsProps {
  all: Everything;
  reload: () => Promise<void>;
  /** Only the ones of these jobs, on their own page. */
  jobs?: Job[];
}

/** Backups in which far more changed than usual, before anything else on the page. */
export function Alarms({ all, reload, jobs }: AlarmsProps) {
  return all.overview.alarms
    .filter(({ jobId }) => jobs === undefined || jobs.some(({ id }) => id === jobId))
    .map((alarm) => {
      const known = all.jobs.find(({ id }) => id === alarm.jobId);
      const device = all.devices.find(({ id }) => id === known?.deviceId);
      const names = [known?.name, device?.name].filter((name) => name !== undefined);
      return <OneAlarm key={alarm.id} alarm={alarm} names={names.join(", ")} reload={reload} />;
    });
}

interface OneAlarmProps {
  alarm: Alarm;
  names: string;
  reload: () => Promise<void>;
}

function OneAlarm({ alarm, names, reload }: OneAlarmProps) {
  const { sending, error, send } = useSending();
  const title = `alarm-${String(alarm.id)}`;
  return (
    <section className="card alarm" aria-labelledby={title}>
      <Icon name="warning" />
      <div>
        <h2 id={title}>{text("alarm.title")}</h2>
        <p className="muted">{names}</p>
        <p>
          {text("alarm.text", {
            when: dateTime(alarm.at * 1000),
            changed: count(alarm.changed),
            removed: count(alarm.removed),
            total: count(alarm.total),
          })}
        </p>
        <p>{text("alarm.advice")}</p>
        <div className="actions at-start">
          {alarm.before === null ? (
            <Link to={`/runs/${String(alarm.id)}`} className="button">
              {text("run.details")}
            </Link>
          ) : (
            <>
              <Link to={snapshotAddress(alarm.before, null)} className="button">
                {text("alarm.before")}
              </Link>
              <Link to={changesAddress(alarm.id, alarm.before)} className="button quiet">
                {text("alarm.changes")}
              </Link>
            </>
          )}
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void send(() => dismissAlarm(alarm.id)).then(reload)}
          >
            {text("alarm.dismiss")}
          </button>
        </div>
        <div role="alert">
          <ErrorText error={error} />
        </div>
      </div>
    </section>
  );
}
