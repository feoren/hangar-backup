// What the rules of a job come to, in words, while somebody sets them.

import { useCallback } from "react";

import { fetchOverview, fetchStorage, type Answer, type Retention, type Schedule } from "./api";
import { serverNow } from "./calendar";
import { bytes, date } from "./format";
import { growthOf, reachOf, roomFor, type Growth, type Reach } from "./reach";
import { language, text } from "./text";
import { useLoaded } from "./useLoaded";

const DAY_MS = 86_400_000;
/** As far back as the runs of the overview go. */
const LOOKED_AT = 30;

interface RetentionPreviewProps {
  /** `null` for a new one, of which there are no figures. */
  job: number | null;
  retention: Retention;
  schedules: Schedule[];
  /** A drive starts it as well. */
  connects: boolean;
}

export function RetentionPreview({ job, retention, schedules, connects }: RetentionPreviewProps) {
  const load = useCallback(() => fetchGrowth(job), [job]);
  // Without the figures the sentence about the time is there all the same.
  const { value: growth } = useLoaded(load, null);
  const reach = reachOf(retention, schedules, connects);
  const room = reach && growth ? roomText(reach, growth) : null;
  return (
    <div className="reach" role="status">
      {reach && <p>{reachText(reach)}</p>}
      {room !== null && <p className="muted">{room}</p>}
    </div>
  );
}

async function fetchGrowth(job: number | null): Promise<Answer<Growth | null>> {
  if (job === null) return { ok: true, value: null };
  const [storage, overview] = await Promise.all([
    fetchStorage(LOOKED_AT, -new Date().getTimezoneOffset()),
    fetchOverview(),
  ]);
  if (!storage.ok) return storage;
  if (!overview.ok) return overview;
  const { history } = overview.value;
  return {
    ok: true,
    value: growthOf(job, storage.value.jobs, history, LOOKED_AT, serverNow() / 1000),
  };
}

/** "90 days", "6 months", "2 years": as exact as an estimate may sound. */
export function spanText({ kind, days }: Exclude<Reach, { kind: "all" }>): string {
  const [value, unit] =
    days <= 120 ? [days, "day"] : days < 730 ? [days / 30.44, "month"] : [days / 365.25, "year"];
  return new Intl.NumberFormat(language, {
    style: "unit",
    unit,
    unitDisplay: "long",
    maximumFractionDigits: 0,
    // "At least" is not rounded up.
  }).format(kind === "at_least" ? Math.floor(value) : Math.round(value));
}

function reachText(reach: Reach): string {
  if (reach.kind === "all") return text("retention.reach.all");
  const span = spanText(reach);
  return reach.kind === "about"
    ? text("retention.reach", { span, date: date(serverNow() - reach.days * DAY_MS) })
    : text("retention.reach.at_least", { span });
}

function roomText(reach: Reach, growth: Growth): string | null {
  if (reach.kind === "about")
    return text("retention.room", { size: bytes(roomFor(growth, reach.days)) });
  return reach.kind === "all"
    ? text("retention.room.grows", { size: bytes(growth.dayBytes * LOOKED_AT) })
    : null;
}
