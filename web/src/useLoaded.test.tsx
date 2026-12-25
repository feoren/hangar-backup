// Nobody looks at a hidden page, but its tab says how far a backup is.

import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { clear, show } from "./testing";
import { useLoaded } from "./useLoaded";

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  clear();
});

const runs = (value: { running: boolean }) => value.running;

async function askedWhileHidden(running: boolean) {
  const load = vi.fn(() => Promise.resolve({ ok: true as const, value: { running } }));
  function Page() {
    const { value } = useLoaded(load, 3_000, runs);
    return String(value?.running);
  }
  await show(<Page />);
  vi.useFakeTimers();
  clear();
  load.mockClear();
  const rendered = show(<Page />);
  await vi.advanceTimersByTimeAsync(10);
  await rendered;
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  await act(() => vi.advanceTimersByTimeAsync(63_000));
  return load.mock.calls.length;
}

it("keeps asking behind another tab while something goes on, and slowly", async () => {
  const count = await askedWhileHidden(true);
  expect(count).toBeGreaterThanOrEqual(4);
  expect(count).toBeLessThanOrEqual(7);
});

it("is quiet there when nothing goes on", async () => {
  expect(await askedWhileHidden(false)).toBe(1);
});
