import { fetchRuns, RUNS_PER_PAGE, type Run } from "./api";

/** What a job is left with once some of its backups are gone. */
export type Left = "enough" | "no_full" | "nothing";

/** Looks at no more than this many pages; a backup that old is no answer for today anyway. */
const MOST_PAGES = 20;

/** Whether a job keeps a backup, and a full one if a full one goes; `null` when nobody can say. */
export async function whatIsLeft(chosen: Run[]): Promise<Left | null> {
  const first = chosen[0];
  if (!first) return "enough";
  const gone = new Set(chosen.map(({ id }) => id));
  // Every backup of an image is a full one.
  const loses = chosen.some(({ kind, image }) => kind === "full" && !image);
  let [any, full] = [false, false];
  let before: number | null = null;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const answer = await fetchRuns({ job: first.jobId, before });
    if (!answer.ok) return null;
    for (const run of answer.value) {
      if (!run.restorable || gone.has(run.id)) continue;
      any = true;
      full ||= run.kind === "full";
    }
    if (any && (full || !loses)) return "enough";
    before = answer.value.at(-1)?.id ?? null;
    if (answer.value.length < RUNS_PER_PAGE) break;
  }
  return any ? "no_full" : "nothing";
}
