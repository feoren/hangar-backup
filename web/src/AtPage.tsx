import { useCallback, useEffect } from "react";

import { findAt } from "./at";
import { shownPath } from "./paths";
import { Link, navigate, snapshotAddress } from "./router";
import { text } from "./text";
import { belowDevice } from "./trail";
import { PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** Opens the newest backup that has this folder, right there; otherwise it says there is none, or how
 * many it looked into. */
export function AtPage({ id, path }: { id: number; path: string }) {
  const load = useCallback(() => findAt(id, path), [id, path]);
  const { value, error, reload } = useLoaded(load, null);
  const found = value?.backup ?? null;
  const there = value?.path ?? path;
  useEffect(() => {
    // "Back" leads to where somebody came from and not here again.
    if (found !== null) navigate(snapshotAddress(found, there), "replace");
  }, [found, there]);
  if (!value || found !== null) return <Waiting error={error} retry={reload} />;
  const { device, looked, all } = value;
  return (
    <>
      <PageTitle title={text(all ? "at.none" : "at.unsure")} trail={belowDevice(device)} />
      <section className="card step">
        <p className="cover-folder">
          <code>{shownPath(there, device.platform)}</code>
        </p>
        <p>
          {all
            ? text("at.none.text", { device: device.name })
            : text("at.unsure.text", { device: device.name, count: looked })}
        </p>
        <Link to={`/devices/${String(id)}`} className="button quiet">
          {text("at.device")}
        </Link>
      </section>
    </>
  );
}
