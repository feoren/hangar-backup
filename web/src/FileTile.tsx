import { useEffect, useRef, useState } from "react";

import { FileIcon } from "./FileIcon";
import type { FileRowProps } from "./FileRow";
import { Link } from "./router";
import { text } from "./text";
import { THUMB_HEIGHT, THUMB_WIDTH, type PictureOf } from "./thumbs";

/** What `FileRow` is in a list, with the picture itself above its name. */
export function FileTile(props: FileRowProps) {
  const { type, name, to, open, children, mark, pick, chosen, actions, picture } = props;
  return (
    <li className="entry file-tile" data-chosen={chosen === true ? true : undefined}>
      {pick}
      <span className="tile-picture" data-type={type}>
        {picture ? <Thumb {...picture} /> : <FileIcon name={type} size={40} />}
      </span>
      <span className="entry-name">
        {to !== undefined ? (
          <Link to={to}>{name}</Link>
        ) : open ? (
          <button
            type="button"
            className="entry-open"
            title={`${name}: ${text("preview.of")}`}
            onClick={open}
          >
            {name}
          </button>
        ) : (
          <span>{name}</span>
        )}
        <small>{children}</small>
        {mark}
      </span>
      {actions && <span className="entry-actions">{actions}</span>}
    </li>
  );
}

/** The sign of a file until its picture is there. The name beside it says what it is. */
function Thumb({ thumbs, snapshot, path }: PictureOf) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [there, setThere] = useState(false);
  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    let back: (() => void) | undefined;
    const watch = new IntersectionObserver(
      (entries) => {
        const inView = entries.at(-1)?.isIntersecting ?? false;
        back?.();
        back = undefined;
        if (!inView) return;
        back = thumbs.want(snapshot, path, (small) => {
          element.getContext("2d")?.drawImage(small, 0, 0);
          setThere(true);
          // Drawn once, it stays.
          watch.disconnect();
        });
      },
      { rootMargin: "120px" },
    );
    watch.observe(element);
    return () => {
      watch.disconnect();
      back?.();
    };
  }, [thumbs, snapshot, path]);
  return (
    <>
      <canvas
        ref={canvas}
        width={THUMB_WIDTH}
        height={THUMB_HEIGHT}
        data-there={there || undefined}
        aria-hidden="true"
      />
      {!there && <FileIcon name="file" size={40} />}
    </>
  );
}
