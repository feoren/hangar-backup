// Downloads. A browser only says that one failed, so the server is asked first: what it refuses is
// said with its reason, everything else goes to the browser, with a ticket in the address.

import { useEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";

import { ticketed, tryDownload, type Answer } from "./api";
import { inSeconds } from "./format";
import { text } from "./text";

/** The answer is mostly there at once: only a longer wait is said, so that nothing flashes. */
const WAIT_IS_LONG_MS = 400;

type Refused = Extract<Answer<unknown>, { ok: false }>;

/** For a link to `href`: `start` is its click, `said` belongs near it. */
export function useDownload(href: string) {
  const [asked, setAsked] = useState(href);
  const [refused, setRefused] = useState<Refused | null>(null);
  /** Ends the question that is waited for. */
  const [cancel, setCancel] = useState<(() => void) | null>(null);
  if (asked !== href) {
    // The reason belongs to one file, not to the next one the same link stands for.
    setAsked(href);
    setRefused(null);
    setCancel(null);
  }
  const question = useRef<AbortController>(undefined);
  // Whoever left the page or went on to another file no longer wants it.
  useEffect(
    () => () => {
      question.current?.abort();
      question.current = undefined;
    },
    [href],
  );
  const ask = async (link: HTMLAnchorElement) => {
    const own = new AbortController();
    question.current = own;
    setRefused(null);
    const long = setTimeout(() => {
      setCancel(() => () => {
        own.abort();
        question.current = undefined;
        setCancel(null);
        link.focus();
      });
    }, WAIT_IS_LONG_MS);
    own.signal.addEventListener("abort", () => {
      clearTimeout(long);
    });
    const there = await tryDownload(href, own.signal);
    const answer = there.ok ? await ticketed(href, own.signal) : there;
    clearTimeout(long);
    if (own.signal.aborted) return;
    question.current = undefined;
    setCancel(null);
    if (!answer.ok) {
      setRefused(answer);
      return;
    }
    loadOnce(answer.value, link.download, link);
  };
  const start = (event: MouseEvent<HTMLAnchorElement>) => {
    if (event.isDefaultPrevented()) return;
    event.preventDefault();
    if (!question.current) void ask(event.currentTarget);
  };
  const said = refused ? (
    <DownloadError refused={refused} />
  ) : (
    cancel && (
      <small className="waits">
        <span role="status">{text("loading")}</span>{" "}
        <button type="button" className="link" onClick={cancel}>
          {text("cancel")}
        </button>
      </small>
    )
  );
  return { start, said };
}

/** Has the browser load `address` as a file. It is good once, so it never stands in the page. */
export function loadOnce(address: string, name: string, link: HTMLElement) {
  const own = document.createElement("a");
  own.href = address;
  own.download = name;
  // Beside it: what lies outside of an open dialog may take no click.
  link.after(own);
  own.click();
  own.remove();
}

function DownloadError({ refused: { error, retryAfter } }: { refused: Refused }) {
  return (
    <span role="alert" className="error">
      {error === "busy" && retryAfter !== undefined
        ? text("error.busy.after", { when: inSeconds(retryAfter) })
        : text(`error.${error}`)}
    </span>
  );
}

interface DownloadLinkProps {
  href: string;
  /** The name of the file it is saved as. */
  download: string;
  children: ReactNode;
}

/** A button that downloads; why there is nothing stands beside it. */
export function DownloadLink({ href, download, children }: DownloadLinkProps) {
  const { start, said } = useDownload(href);
  return (
    <>
      <a className="button quiet" href={href} download={download} onClick={start}>
        {children}
      </a>
      {said}
    </>
  );
}
