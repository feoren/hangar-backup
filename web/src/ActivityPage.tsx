import { useCallback, useState } from "react";

import type { Answer, ErrorCode } from "./api";
import { serverNow } from "./calendar";
import { byDay, clock, dayName } from "./days";
import { count } from "./format";
import { ACTIVITY_PER_PAGE, fetchActivity, type Activity } from "./people";
import { Link } from "./router";
import { cardAddress } from "./settingsCards";
import { text } from "./text";
import { ErrorText, PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 10_000;

interface Loaded {
  deeds: Activity[];
  nowMs: number;
}

/** Who did what. Never names a file. */
export function ActivityPage() {
  const load = useCallback(async (): Promise<Answer<Loaded>> => {
    const deeds = await fetchActivity(null);
    return deeds.ok ? { ok: true, value: { deeds: deeds.value, nowMs: serverNow() } } : deeds;
  }, []);
  const { value, error, reload } = useLoaded(load, REFRESH_MS);
  return (
    <>
      <PageTitle title={text("activity")} />
      <p className="subtitle">
        <Link to={cardAddress("members")}>{text("nav.settings")}</Link>
      </p>
      <p className="muted">{text("activity.text")}</p>
      {error && <Waiting error={error} retry={reload} />}
      {!value && !error && <Waiting error={null} />}
      {value && <Deeds {...value} />}
    </>
  );
}

function Deeds({ deeds: newest, nowMs }: Loaded) {
  const [older, setOlder] = useState<Activity[]>([]);
  const [end, setEnd] = useState(false);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState<ErrorCode | null>(null);
  const last = newest.at(-1);
  // New ones push others off the first page; none may show up twice.
  const deeds = [...newest, ...older.filter(({ id }) => !last || id < last.id)];
  if (deeds.length === 0) return <p className="card empty">{text("activity.none")}</p>;
  const loadMore = async () => {
    setLoading(true);
    const answer = await fetchActivity(deeds.at(-1)?.id ?? null);
    setLoading(false);
    setFailed(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    setOlder([...deeds, ...answer.value]);
    setEnd(answer.value.length < ACTIVITY_PER_PAGE);
  };
  return (
    <>
      <div className="lists">
        {byDay(deeds, ({ at }) => at * 1000).map(({ startMs, items }) => (
          <section key={startMs} className="day">
            <h2>{dayName(startMs, nowMs)}</h2>
            <ul className="card rows deeds">
              {items.map((deed) => (
                <Row key={deed.id} {...deed} />
              ))}
            </ul>
          </section>
        ))}
      </div>
      <div role="alert">
        <ErrorText error={failed} />
      </div>
      {!end && deeds.length >= ACTIVITY_PER_PAGE && (
        <button type="button" className="quiet" disabled={loading} onClick={() => void loadMore()}>
          {text("more")}
        </button>
      )}
    </>
  );
}

/** Who did it when it was no member with a name. */
const ACTOR = {
  admin: "admin",
  member: "activity.unknown",
  stick: "rescue",
  guest: "activity.guest",
} as const;

function Row({ at, role, member, deed, about, count: amount, address }: Activity) {
  return (
    <li className="row">
      <span className="row-time">{clock(at * 1000)}</span>
      <span className="row-what">
        {deed === "code_missing" && amount !== null
          ? text("deed.code_missing.wrong", { count: amount })
          : text(`deed.${deed}`)}
        {/* How many backups, or how often within the hour. */}
        {amount !== null &&
          deed !== "code_missing" &&
          (deed === "backups_deleted" ? `: ${count(amount)}` : ` (${count(amount)}×)`)}
        {about !== null && <small>{about}</small>}
      </span>
      <span className="row-state">
        {member ?? text(ACTOR[role])}
        {address !== null && <small>{text("activity.address", { address })}</small>}
      </span>
    </li>
  );
}
