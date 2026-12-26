import type { Platform } from "./api";
import { bytes } from "./format";
import { isLeftOut, LEAVE_OUT, patternsOf, RISKY, tick, type LeaveOut } from "./leaveOut";
import type { Measured } from "./measure";
import { text } from "./text";
import { Toggle } from "./ui";

interface LeaveOutGroupsProps {
  platform: Platform;
  /** The patterns as typed, one per line. */
  excludes: string;
  change: (excludes: string) => void;
  /** What each group saves, once the computer has said it. */
  measured: Measured | null;
}

/** What many people leave out, to tick. Each writes its patterns into the field below. */
export function LeaveOutGroups({ platform, excludes, change, measured }: LeaveOutGroupsProps) {
  const saves = (group: LeaveOut) => {
    const size = measured?.groups.find(({ id }) => id === group);
    if (!measured || !size) return null;
    return size.bytes === 0
      ? text(measured.partial ? "leave.nothing.yet" : "leave.nothing")
      : text(measured.partial ? "leave.saves.least" : "leave.saves", { size: bytes(size.bytes) });
  };
  return (
    <fieldset className="leave-out">
      <legend>{text("leave")}</legend>
      <p className="muted">{text("leave.hint")}</p>
      <ul>
        {LEAVE_OUT.map((group) => {
          const name = text(`leave.${group}`);
          const saved = saves(group);
          return (
            <li key={group}>
              <Toggle
                label={name}
                hint={
                  <>
                    {text(`leave.${group}.hint`)}
                    {saved !== null && <span className="saves">{saved}</span>}
                    {RISKY.includes(group) && <span className="risk">{text("leave.risk")}</span>}
                  </>
                }
                checked={isLeftOut(excludes, group, platform)}
                change={(on) => {
                  change(tick(excludes, group, on, platform));
                }}
              />
              <details>
                <summary aria-label={text("leave.patterns.of", { name })}>
                  {text("leave.patterns")}
                </summary>
                <ul className="patterns">
                  {patternsOf(group, platform).map((pattern) => (
                    <li key={pattern}>
                      <code>{pattern}</code>
                    </li>
                  ))}
                </ul>
              </details>
            </li>
          );
        })}
      </ul>
    </fieldset>
  );
}
