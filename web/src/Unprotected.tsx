import { useCallback, useState, type ReactNode } from "react";

import type { Device, Job } from "./api";
import { serverNow } from "./calendar";
import { ago, bytes } from "./format";
import { Icon } from "./Icon";
import { isBelow, shownPath } from "./paths";
import { Link, newJobAddress } from "./router";
import {
  changeHidden,
  driveName,
  fetchSuggestions,
  folderName,
  lookAgain,
  restingJob,
  restingText,
  type Suggestions,
} from "./suggestions";
import { text } from "./text";
import { Done, ErrorText, useSending } from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 60_000;
/** More at once would look like an alarm. */
const SHOWN_AT_ONCE = 4;

interface Spot {
  /** The job that has it and is off for now. */
  resting: Job | undefined;
  path: string;
  name: string;
  about: string;
  hidden: boolean;
}

/** The folders and drives no job takes along at the moment. The drive with the system is no news: what matters on
 * it are the folders. */
function spotsOf(known: Suggestions, jobs: Job[], { platform }: Device): Spot[] {
  const taken = jobs.filter(({ enabled }) => enabled).flatMap(({ paths }) => paths);
  const about = (path: string, otherwise: string) => {
    const resting = restingJob(path, jobs, platform);
    return { resting, about: resting ? restingText(resting) : otherwise };
  };
  const folders = known.folders
    .filter(({ covered }) => !covered)
    .map((folder) => ({
      path: folder.path,
      name: folderName(folder, known.folders),
      ...about(folder.path, shownPath(folder.path, platform)),
      hidden: folder.hidden,
    }));
  const drives = known.drives
    .filter(({ covered, system }) => !covered && !system)
    .map((drive) => ({
      path: drive.path,
      name: driveName(drive, platform),
      ...about(
        drive.path,
        taken.some((path) => isBelow(path, drive.path))
          ? text("unprotected.part")
          : text("unprotected.used", { size: bytes(Math.max(0, drive.size - drive.free)) }),
      ),
      hidden: drive.hidden,
    }));
  return [...folders, ...drives];
}

interface UnprotectedProps {
  device: Device;
  /** Those of the device. */
  jobs: Job[];
}

/** A calm hint beside the jobs of a computer. */
export function Unprotected({ device, jobs }: UnprotectedProps) {
  const load = useCallback(() => fetchSuggestions(device.id), [device.id]);
  const { value, reload } = useLoaded(load, REFRESH_MS);
  const { sending, error, send } = useSending();
  const [news, setNews] = useState({ said: "", turn: 0 });
  const [all, setAll] = useState(false);
  // It never said anything, or it cannot: nothing to show, and nothing that is wrong.
  if (!value) return null;
  const spots = spotsOf(value, jobs, device);
  const open = spots.filter((spot) => !spot.hidden);
  const hidden = spots.filter((spot) => spot.hidden);
  if (spots.length === 0) return null;
  // An image may well hold them; which ones, nobody can tell from here.
  const hint = jobs.some(({ image }) => image) ? "unprotected.hint.image" : "unprotected.hint";

  const change = async (spot: Spot, hide: boolean) => {
    const answer = await send(() =>
      changeHidden(device.id, hide ? { hide: [spot.path] } : { show: [spot.path] }),
    );
    if (!answer?.ok) return;
    await reload();
    setNews(({ turn }) => ({
      said: text(hide ? "unprotected.hidden" : "unprotected.shown", { name: spot.name }),
      turn: turn + 1,
    }));
  };
  const look = async () => {
    if (sending) return;
    const answer = await send(() => lookAgain(device.id));
    if (answer?.ok) await reload();
  };
  const shown = all ? open : open.slice(0, SHOWN_AT_ONCE);
  return (
    <section className="card unprotected" aria-labelledby="unprotected">
      <h2 id="unprotected">{text("unprotected")}</h2>
      {open.length > 0 && <p className="muted">{text(hint)}</p>}
      {news.turn > 0 && (
        <Done key={news.turn} focused>
          {news.said}
        </Done>
      )}
      <Spots spots={shown}>
        {(spot) => (
          <>
            {spot.resting ? (
              <Link
                to={`/jobs/${String(spot.resting.id)}`}
                className="button quiet"
                label={`${text("job.open")}: ${spot.resting.name}`}
              >
                {text("job.open")}
              </Link>
            ) : (
              <Link
                to={newJobAddress(device.id, [spot.path])}
                className="button quiet"
                label={text("unprotected.take.named", { name: spot.name })}
              >
                {text("unprotected.take")}
              </Link>
            )}
            <button
              type="button"
              className="plain"
              disabled={sending}
              aria-label={`${text("unprotected.hide")}: ${spot.name}`}
              onClick={() => void change(spot, true)}
            >
              {text("unprotected.hide")}
            </button>
          </>
        )}
      </Spots>
      {shown.length < open.length && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setAll(true);
            }}
          >
            {text("more")}
          </button>
        </div>
      )}
      {hidden.length > 0 && (
        <details className="hidden-spots">
          <summary>{text("unprotected.hidden.count", { count: hidden.length })}</summary>
          <Spots spots={hidden}>
            {(spot) => (
              <button
                type="button"
                className="quiet"
                disabled={sending}
                aria-label={`${text("unprotected.show")}: ${spot.name}`}
                onClick={() => void change(spot, false)}
              >
                {text("unprotected.show")}
              </button>
            )}
          </Spots>
        </details>
      )}
      <p className="seen muted">
        <span role="status">
          {text("unprotected.seen", { when: ago(Math.floor(value.seenMs / 1000), serverNow()) })}
        </span>
        {device.online && device.canFolders && (
          <button
            type="button"
            className="plain"
            aria-disabled={sending}
            onClick={() => void look()}
          >
            {text("unprotected.again")}
          </button>
        )}
      </p>
      <div role="alert">
        <ErrorText error={error} />
      </div>
    </section>
  );
}

function Spots({ spots, children }: { spots: Spot[]; children: (spot: Spot) => ReactNode }) {
  if (spots.length === 0) return null;
  return (
    <ul className="spots">
      {spots.map((spot) => (
        <li key={spot.path}>
          <Icon name="folder" />
          <span className="spot-name">
            {spot.name}
            <small>{spot.about}</small>
          </span>
          <span className="spot-actions">{children(spot)}</span>
        </li>
      ))}
    </ul>
  );
}
