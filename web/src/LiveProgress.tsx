import type { Run } from "./api";
import { share, speed } from "./format";
import { followed, leftText, paceOf, partOf } from "./live";
import { text } from "./text";

/** How far a running backup is: a bar, and in words how fast it goes and how long it still takes.
 * Without what the server expects nobody knows how far it is: then the bar only says it runs. */
export function LiveProgress({ run, nowMs }: { run: Run; nowMs: number }) {
  const part = partOf(run);
  const samples = followed(run);
  if (part === null) return <progress aria-label={text("state.running")} />;
  const pace = paceOf(samples, run, nowMs);
  const left = pace && leftText(pace);
  return (
    <>
      <progress aria-label={text("state.running")} value={part} max={1} />
      <small className="live">
        <strong>{share(part)}</strong>
        {pace && <span>{speed(pace.speed)}</span>}
        <span>{left === null ? text("live.counting") : text("live.left", { time: left })}</span>
      </small>
    </>
  );
}
