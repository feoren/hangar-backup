// The computer makes no backups for a while: choosing for how long, saying so, and going on. Not
// the same as a job that somebody switched off.

import { useState } from "react";

import { pauseDevice, resumeDevice, type Device, type Pause } from "./api";
import { comingMoment } from "./days";
import { Icon } from "./Icon";
import { useRights } from "./rights";
import { text } from "./text";
import { Confirm, Done, ErrorText, MoreMenu, useSending } from "./ui";

const HOUR_MS = 3_600_000;
const MORNING_HOUR = 7;
/** Before that hour "tomorrow morning" is the one of the same day. */
const NIGHT_ENDS = 4;
/** A run that waits longer ends and is made again (`MAX_HOLD_SECONDS` of the protocol). */
const LONGEST_WAIT_MS = 2 * HOUR_MS;

/** The next morning, by the clock of the reader. */
export function nextMorning(nowMs: number): number {
  const now = new Date(nowMs);
  const days = now.getHours() < NIGHT_ENDS ? 0 : 1;
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, MORNING_HOUR).getTime();
}

interface PauseProps {
  device: Device;
  nowMs: number;
  reload: () => Promise<void>;
}

/** Pauses the backups of a computer; while they are, it sets another end. */
export function PauseMenu({ device, nowMs, reload, brief }: PauseProps & { brief?: boolean }) {
  const { manage } = useRights();
  const { sending, error, send } = useSending();
  if (!manage || device.detached) return null;
  // Beside the banner a short menu would only say the same.
  if (!device.canPause || (brief && device.pause)) return null;
  const morning = nextMorning(nowMs);
  const pause = async (minutes: number | null) => {
    const answer = await send(() => pauseDevice(device.id, minutes));
    if (answer?.ok) await reload();
  };
  const ends = [
    { label: text("pause.hour"), minutes: 60, until: nowMs + HOUR_MS },
    {
      label: text("pause.morning"),
      minutes: Math.ceil((morning - nowMs) / 60_000),
      until: morning,
    },
    { label: text("pause.open"), minutes: null, until: null },
  ];
  return (
    <div className="pause-menu">
      <MoreMenu
        label={device.pause ? text("pause.change") : text("pause.of", { name: device.name })}
        face={
          <>
            <Icon name="pause" />
            {!brief && text(device.pause ? "pause.change" : "pause")}
          </>
        }
      >
        {ends.map(({ label, minutes, until }) => (
          <button
            key={label}
            type="button"
            className="plain"
            disabled={sending}
            onClick={() => void pause(minutes)}
          >
            {label}
            {until !== null && <small>{comingMoment(until, nowMs)}</small>}
          </button>
        ))}
      </MoreMenu>
      <div role="alert">
        <ErrorText error={error} />
      </div>
    </div>
  );
}

/** Until when a computer is paused, with the way to go on. */
export function Paused({ device, nowMs, reload, brief }: PauseProps & { brief?: boolean }) {
  const { manage } = useRights();
  const { sending, error, send } = useSending();
  /** Which pause was ended here. */
  const [resumed, setResumed] = useState<number | null>(null);
  const { pause } = device;
  // Another pause that ends by its clock takes nobody's focus.
  if (pause && resumed !== null && pause.sinceMs !== resumed) setResumed(null);
  const resume = async () => {
    const answer = await send(() => resumeDevice(device.id));
    if (!answer?.ok) return;
    setResumed(pause?.sinceMs ?? null);
    await reload();
  };
  if (pause === null) {
    // The button went with the pause; this takes its focus.
    return resumed !== null && <Done focused>{text("pause.over")}</Done>;
  }
  return (
    <div className="notice banner still paused">
      <Icon name="pause" />
      <div className="held-text">
        <p role="status">
          <strong>{pausedText(pause, nowMs)}</strong>
        </p>
        {!brief && <p>{text("pause.text")}</p>}
        {pause.by === "device" && <small>{text("pause.device")}</small>}
      </div>
      {manage && (
        <button
          type="button"
          className="quiet"
          aria-disabled={sending}
          aria-label={`${text("pause.resume")}: ${device.name}`}
          onClick={() => void resume()}
        >
          {text("pause.resume")}
        </button>
      )}
      <div role="alert">
        <ErrorText error={error} />
      </div>
    </div>
  );
}

const pausedText = ({ untilMs }: Pause, nowMs: number) =>
  untilMs === null
    ? text("pause.endless")
    : text("pause.until", { when: comingMoment(untilMs, nowMs) });

interface AskToResumeProps {
  device: Device;
  /** Starts the backup that was asked for. */
  start: () => Promise<void>;
  close: () => void;
}

/** Backing up now while the computer is paused: only when it goes on altogether. */
export function AskToResume({ device, start, close }: AskToResumeProps) {
  return (
    <Confirm
      title={text("pause.ask")}
      action={text("pause.ask.go")}
      harmless
      request={() => resumeDevice(device.id)}
      done={() => {
        close();
        void start();
      }}
      close={close}
    >
      {text("pause.ask.text", { name: device.name })}
    </Confirm>
  );
}

interface WaitsProps {
  pause: Pause | null;
  nowMs: number;
}

/** When a run goes on that is held, or what it waits for. */
export function Waits({ pause, nowMs }: WaitsProps) {
  if (pause === null) return <small role="status">{text("pause.soon")}</small>;
  const { sinceMs, untilMs } = pause;
  return untilMs !== null && untilMs - sinceMs <= LONGEST_WAIT_MS ? (
    <small role="status">{text("pause.waits", { when: comingMoment(untilMs, nowMs) })}</small>
  ) : (
    <small role="status">
      {text("pause.waits.open")} {text("pause.waits.long")}
    </small>
  );
}
