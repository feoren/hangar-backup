// The storage map: a folder as an area, and what lies in it as large as the space it takes.

import { useLayoutEffect, useMemo, useRef, useState } from "react";

import type { Device, Job } from "./api";
import { isInJob, leftOut } from "./exclude";
import { bytes, share } from "./format";
import { Icon } from "./Icon";
import { mapped } from "./mapped";
import { lastName, shownPath } from "./paths";
import { largeAddress, Link } from "./router";
import type { LargeFolders } from "./suggestions";
import { text } from "./text";

/** Until it was measured, and where nothing can be. */
const WIDTH = 640;
const heightOf = (width: number) => (width < 480 ? 420 : 460);

interface LargeMapProps {
  folders: LargeFolders;
  job: Job;
  platform: Device["platform"];
  /** Everything is in the list, also what is too small here. */
  showList: () => void;
}

export function LargeMap({ folders, job, platform, showList }: LargeMapProps) {
  const map = useRef<HTMLUListElement>(null);
  const [width, setWidth] = useState(WIDTH);
  useLayoutEffect(() => {
    const element = map.current;
    if (!element) return;
    const measure = () => {
      if (element.clientWidth > 0) setWidth(element.clientWidth);
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(element);
    return () => {
      watch.disconnect();
    };
  }, []);
  const height = heightOf(width);
  const { tiles, unseen } = useMemo(() => mapped(folders, width, height), [folders, width, height]);
  const total = tiles.reduce((sum, tile) => sum + tile.bytes, unseen);
  return (
    <>
      <p className="muted">{text("large.map.hint")}</p>
      <ul
        ref={map}
        className="large-map"
        aria-label={text("large.map")}
        style={{ height: `${String(height)}px` }}
      >
        {tiles.map(({ item, bytes: size, area }) => {
          const part = size / total;
          const isOut =
            item !== null &&
            (leftOut(item.path, job, platform) !== null || !isInJob(item.path, job, platform));
          const name = item ? shownPath(lastName(item.path), platform) : text("large.map.rest");
          const facts = [
            name,
            bytes(size),
            share(Math.max(0.01, part)),
            isOut && text("large.out"),
          ].filter((fact) => fact !== false);
          const said = facts.join(", ");
          const face = (
            <>
              <span className="tile-name">
                {item && <Icon name={item.isFolder ? "folder" : "file"} />}
                <span>{name}</span>
              </span>
              <small>{bytes(size)}</small>
            </>
          );
          return (
            <li
              key={item?.path ?? ""}
              title={said}
              data-out={isOut || undefined}
              style={{
                left: `${String(area.left)}px`,
                top: `${String(area.top)}px`,
                width: `${String(area.width)}px`,
                height: `${String(area.height)}px`,
                background: item ? ground(part) : undefined,
              }}
            >
              {item === null ? (
                <button
                  type="button"
                  className="map-tile"
                  data-rest
                  aria-label={text("large.map.rest.open", { size: bytes(size) })}
                  onClick={showList}
                >
                  {face}
                </button>
              ) : item.isFolder ? (
                <Link to={largeAddress(job.id, item.path)} className="map-tile" label={said}>
                  {face}
                </Link>
              ) : (
                <span className="map-tile">
                  <span className="unseen">{said}</span>
                  <span aria-hidden="true" className="map-face">
                    {face}
                  </span>
                </span>
              )}
            </li>
          );
        })}
      </ul>
      {unseen > 0 && <p className="muted">{text("large.map.unseen", { size: bytes(unseen) })}</p>}
    </>
  );
}

/** One color, stronger for what takes more: the size is said by the area and in words already. */
const ground = (part: number) =>
  `color-mix(in srgb, var(--mark) ${String(Math.round(7 + 21 * Math.min(1, part * 2)))}%, var(--panel))`;
