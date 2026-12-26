// Why something went wrong, in the language of the reader. The server sends a code and an English
// message (docs/http-api.md, "Reasons"). The sentences are only loaded once one is shown.

import { useEffect, useState } from "react";

import { object, optional, text as string } from "./check";
import type { Language } from "./i18n";
import { plain, plainLines } from "./paths";
import type { en } from "./reasons/en";
import { language } from "./text";
import type * as wire from "./wire";

export type Sentences = Record<keyof typeof en, string>;

export interface Reason {
  /** One of `reason.rs`, or one this interface does not know yet. */
  code: string;
  /** What belongs to it: an exit code, a folder or what the system said. */
  detail: string | null;
}

export const reason = object<wire.Reason, Reason>((value) => ({
  code: value("code", string),
  detail: value("detail", optional(string)),
}));

/** For the fields of an answer: nothing when the server names no reason. */
export const reasonOf = object<{ reason?: wire.Reason | null }, { reason?: Reason }>((value) => {
  const named = value("reason", optional(reason));
  return named === null ? {} : { reason: named };
});

type Load = () => Promise<Sentences>;

const LOADERS: Record<Language, Load> = {
  de: async () => (await import("./reasons/de")).de,
  en: async () => (await import("./reasons/en")).en,
  el: async () => (await import("./reasons/el")).el,
  es: async () => (await import("./reasons/es")).es,
  fr: async () => (await import("./reasons/fr")).fr,
  it: async () => (await import("./reasons/it")).it,
  ja: async () => (await import("./reasons/ja")).ja,
  pl: async () => (await import("./reasons/pl")).pl,
  pt: async () => (await import("./reasons/pt")).pt,
  ru: async () => (await import("./reasons/ru")).ru,
  tr: async () => (await import("./reasons/tr")).tr,
  zh: async () => (await import("./reasons/zh")).zh,
};

/** The sentences of a language, or the English ones; `null` when neither arrives. */
export async function loadSentences(
  wanted: Language,
  load: Load = LOADERS[wanted],
): Promise<Sentences | null> {
  try {
    return await load();
  } catch {
    return wanted === "en" ? null : LOADERS.en().catch(() => null);
  }
}

/** What the detail of a code is; of every other one it is what the system or a program said. */
const DETAILS: Partial<Record<string, keyof Sentences>> = {
  hook_before_exit: "detail.code",
  hook_after_exit: "detail.code",
  drive_moved: "detail.drive",
  owner_not_kept: "detail.count",
  special_left_out: "detail.count",
  restore_waits: "detail.file",
  folder_open_to_all: "detail.folder",
  folder_of_another: "detail.folder",
  hook_after_owed: "detail.script",
  disk_locked: "detail.volume",
  disk_volume_live: "detail.volume",
};

const isKnown = (code: string, sentences: Sentences): code is keyof Sentences =>
  Object.hasOwn(sentences, code) && !code.startsWith("detail.");

/** The sentence and what follows it; the message as it came for a code without a sentence. */
export function reasonTexts(
  sentences: Sentences | null,
  why: Reason | null,
  message: string,
): { sentence: string; detail: string | null } {
  if (why === null || sentences === null || !isKnown(why.code, sentences)) {
    return { sentence: plainLines(message), detail: null };
  }
  const { code, detail } = why;
  const kind = DETAILS[code];
  const said = sentences[kind ?? "detail.said"];
  // Only what somebody said has lines; in a name a break is a trick.
  const shown = kind === undefined ? plainLines : plain;
  return {
    sentence: sentences[code],
    // A function: what the system said may hold signs that `replace` would read.
    detail: detail === null || detail === "" ? null : said.replace("{detail}", () => shown(detail)),
  };
}

let sentences: Promise<Sentences | null> | undefined;

/** `undefined` while they are on their way. */
function useSentences(needed: boolean) {
  const [loaded, setLoaded] = useState<Sentences | null>();
  useEffect(() => {
    if (!needed) return;
    let current = true;
    sentences ??= loadSentences(language);
    void sentences.then((here) => {
      // Without the network this time, the next one may bring them.
      if (here === null) sentences = undefined;
      if (current) setLoaded(here);
    });
    return () => {
      current = false;
    };
  }, [needed]);
  return needed ? loaded : null;
}

/** Why something went wrong and what to do, then what the system said about it. */
export function Why({ reason, message }: { reason: Reason | undefined; message: string }) {
  const sentences = useSentences(reason !== undefined);
  if (sentences === undefined) return null;
  const { sentence, detail } = reasonTexts(sentences, reason ?? null, message);
  return (
    <>
      {sentence}
      {detail !== null && <small className="why-detail">{detail}</small>}
    </>
  );
}
