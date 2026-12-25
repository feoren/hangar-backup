// The reminder of the emergency drill, in the settings.

import { serverNow } from "./calendar";
import { fetchDrill, isDrilled, saveDrill } from "./drill";
import { count, date } from "./format";
import { Icon } from "./Icon";
import { Link } from "./router";
import { text } from "./text";
import { ErrorText, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 30_000;
const PLANS = [90, 180, 365] as const;

export function DrillCard() {
  const { value, error, reload } = useLoaded(fetchDrill, REFRESH_MS);
  const { sending, error: failed, send } = useSending();
  // A server that does not know it yet: nothing to offer.
  if (error === "not_found") return null;
  const known = value?.everyDays ?? null;
  const plans = [...new Set([...PLANS, ...(known === null ? [] : [known])])].sort(
    (one, other) => one - other,
  );
  return (
    <section className="settings card" aria-labelledby="drill">
      <h3 id="drill">
        <Icon name="check" />
        {text("drill")}
      </h3>
      <p>{text("drill.text")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value && (
        <>
          {value.lastAt === null ? (
            <p className="muted">{text("drill.never")}</p>
          ) : (
            <p className={isDrilled(value, serverNow()) ? "ok-line" : "notice"}>
              {text("drill.last", { when: date(value.lastAt * 1000) })}
            </p>
          )}
          <div className="setting-line">
            <div className="field">
              <label htmlFor="drill-plan">{text("drill.plan")}</label>
              <select
                id="drill-plan"
                value={known ?? ""}
                disabled={sending}
                onChange={(event) => {
                  const days = event.target.value === "" ? null : Number(event.target.value);
                  void send(() => saveDrill(days)).then(reload);
                }}
              >
                {plans.map((days) => (
                  <option key={days} value={days}>
                    {text("check.every", { count: count(days) })}
                  </option>
                ))}
                <option value="">{text("drill.plan.never")}</option>
              </select>
            </div>
            <Link to="/drill" className="button quiet">
              {text("drill.open")}
            </Link>
          </div>
        </>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
    </section>
  );
}
