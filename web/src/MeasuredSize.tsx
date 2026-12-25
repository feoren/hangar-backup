import type { Platform } from "./api";
import { bytes, roughly, roughTime } from "./format";
import { Icon } from "./Icon";
import { groupsIn } from "./leaveOut";
import { without } from "./measure";
import { text } from "./text";
import { ErrorText } from "./ui";
import type { Measuring } from "./useMeasure";

interface MeasuredSizeProps {
  measuring: Measuring;
  platform: Platform;
  excludes: string;
  /** Nothing is backed up yet: how long the first backup takes. */
  first: boolean;
}

/** How much the job takes and how long that lasts, before anything is backed up. */
export function MeasuredSize({ measuring, platform, excludes, first }: MeasuredSizeProps) {
  const { can, value, fits, running, error, ask } = measuring;
  const left = groupsIn(excludes, platform);
  if (!can && left.length === 0) return null;
  const all = value && fits ? value : null;
  const size = all && without(all, left);
  const speed = all?.bytesPerSecond ?? null;
  const time = size && speed !== null && speed > 0 ? size.bytes / speed : null;
  return (
    <div className="measured">
      {can && (
        <>
          <div role="status">
            {running ? (
              <p className="muted waiting">
                <span className="pulse" aria-hidden="true" />
                {text("measure.running")}
              </p>
            ) : (
              all &&
              size && (
                <>
                  <p>
                    <strong>
                      {text(all.partial ? "measure.least" : "measure.about", {
                        files: roughly(size.files),
                        size: bytes(size.bytes),
                      })}
                    </strong>
                  </p>
                  {first && time !== null && (
                    <p>
                      {text(all.partial ? "measure.time.least" : "measure.time", {
                        time: roughTime(time),
                      })}
                    </p>
                  )}
                  {all.unreadable > 0 && (
                    <p className="muted">{text("measure.unreadable", { count: all.unreadable })}</p>
                  )}
                </>
              )
            )}
          </div>
          <div role="alert">
            {!running &&
              (error === "unsupported" ? (
                <p className="error">{text("limits.unsupported")}</p>
              ) : (
                <ErrorText error={error} />
              ))}
          </div>
          {!running && !all && (
            <button type="button" className="quiet" onClick={ask}>
              <Icon name="statistics" />
              {text(value || error ? "measure.again" : "measure.start")}
            </button>
          )}
        </>
      )}
      {left.length > 0 && (
        <p className="muted">
          {text("measure.without", {
            names: left.map((group) => text(`leave.${group}`)).join(", "),
          })}
        </p>
      )}
    </div>
  );
}
