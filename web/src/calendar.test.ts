import { afterEach, expect, it, vi } from "vitest";

import type { DayFigures } from "./api";
import {
  askings,
  forgetServerClock,
  localFigures,
  midnights,
  noteServerDate,
  serverNow,
  type Stop,
} from "./calendar";

const DAY = 86_400_000;
const HOUR = 3_600_000;
const MINUTE = 60_000;

/** The midnight that starts day `day` (since 1970) on a clock `offset` minutes ahead of UTC. */
const stop = (day: number, offset: number): Stop => ({ ms: day * DAY - offset * MINUTE, offset });

/** What the server answers to `GET /statistics` for runs started at `runs`: one run each. */
function server(runs: number[], nowMs: number, days: number, offset: number): DayFigures[] {
  const ahead = offset * MINUTE;
  const today = Math.floor((nowMs + ahead) / DAY);
  const first = today + 1 - days;
  const counted = new Map<number, number>();
  for (const run of runs.filter((started) => started >= first * DAY - ahead)) {
    const day = Math.floor((run + ahead) / DAY);
    counted.set(day, (counted.get(day) ?? 0) + 1);
  }
  return [...counted].map(([day, succeeded]) => ({
    day,
    deviceId: 1,
    succeeded,
    warnings: 0,
    failed: 0,
    bytesUploaded: succeeded * 10,
  }));
}

function perDay(stops: Stop[], runs: number[], nowMs: number): number[] {
  const answers = new Map(
    askings(stops, nowMs).map(({ days, offset }) => [offset, server(runs, nowMs, days, offset)]),
  );
  const figures = localFigures(stops, answers);
  return stops
    .slice(1)
    .map((_, index) =>
      figures
        .filter((figure) => figure.day === index)
        .reduce((total, figure) => total + figure.succeeded, 0),
    );
}

it("counts every run on its own calendar day when the clocks go back", () => {
  // Summer time (2 hours ahead) until the night of the second day, which has 25 hours.
  const stops = [stop(20_000, 120), stop(20_001, 120), stop(20_002, 60), stop(20_003, 60)];
  const local = (index: number, hours: number, offset: number) =>
    20_000 * DAY + index * DAY + hours * HOUR - offset * MINUTE;
  const runs = [
    local(0, 0.5, 120),
    local(1, 0.2, 120),
    local(1, 2.5, 120),
    local(1, 23.5, 60),
    local(2, 0.2, 60),
  ];
  const now = (stops[3]?.ms ?? 0) - 3 * HOUR;
  expect(askings(stops, now)).toEqual([
    { offset: 120, days: 4 },
    { offset: 60, days: 2 },
  ]);
  expect(perDay(stops, runs, now)).toEqual([1, 3, 1]);
});

it("counts every run on its own calendar day when the clocks go forward", () => {
  // Winter time (1 hour ahead) until the night of the second day, which has 23 hours.
  const stops = [stop(20_000, 60), stop(20_001, 60), stop(20_002, 120), stop(20_003, 120)];
  const local = (index: number, hours: number, offset: number) =>
    20_000 * DAY + index * DAY + hours * HOUR - offset * MINUTE;
  const runs = [local(0, 23.5, 60), local(1, 0.5, 60), local(1, 23.5, 120), local(2, 0.5, 120)];
  expect(perDay(stops, runs, (stops[3]?.ms ?? 0) - HOUR)).toEqual([1, 2, 1]);
});

it("takes the server's days as they are while the clock stays the same", () => {
  const stops = [stop(20_000, 60), stop(20_001, 60), stop(20_002, 60)];
  const now = (stops[2]?.ms ?? 0) - HOUR;
  expect(askings(stops, now)).toEqual([{ offset: 60, days: 3 }]);
  const answer = server([20_000 * DAY, 20_001 * DAY, 20_001 * DAY + HOUR], now, 3, 60);
  expect(localFigures(stops, new Map([[60, answer]]))).toEqual([
    { day: 0, deviceId: 1, succeeded: 1, warnings: 0, failed: 0, bytesUploaded: 10 },
    { day: 1, deviceId: 1, succeeded: 2, warnings: 0, failed: 0, bytesUploaded: 20 },
  ]);
});

afterEach(() => {
  forgetServerClock();
  vi.useRealTimers();
});

/** Runs `body` with this clock's time zone set to `zone`, and puts the old one back. */
function inZone<T>(zone: string, body: () => T): T {
  const before = process.env.TZ;
  process.env.TZ = zone;
  try {
    return body();
  } finally {
    if (before === undefined) delete process.env.TZ;
    else process.env.TZ = before;
  }
}

const offsets = (stops: Stop[]) => stops.map(({ offset }) => offset);

it("changes the offset from 120 to 60 when Berlin's clocks go back on 25 October 2026", () => {
  inZone("Europe/Berlin", () => {
    const stops = midnights(new Date(2026, 9, 25, 12).getTime(), 2);
    expect(stops.map(({ ms }) => new Date(ms).toISOString())).toEqual([
      "2026-10-23T22:00:00.000Z",
      "2026-10-24T22:00:00.000Z",
      "2026-10-25T23:00:00.000Z",
    ]);
    expect(offsets(stops)).toEqual([120, 120, 60]);
  });
});

it("changes the offset from 60 to 120 when Berlin's clocks go forward on 29 March 2026", () => {
  inZone("Europe/Berlin", () => {
    const stops = midnights(new Date(2026, 2, 29, 12).getTime(), 2);
    expect(stops.map(({ ms }) => new Date(ms).toISOString())).toEqual([
      "2026-03-27T23:00:00.000Z",
      "2026-03-28T23:00:00.000Z",
      "2026-03-29T22:00:00.000Z",
    ]);
    expect(offsets(stops)).toEqual([60, 60, 120]);
  });
});

it("starts a day after a skipped midnight with the offset before the gap", () => {
  // Sao Paulo skipped 00:00 to 01:00 on 4 November 2018.
  inZone("America/Sao_Paulo", () => {
    const stops = midnights(new Date(2018, 10, 4, 12).getTime(), 2);
    const skipped = stops[1];
    expect(skipped && new Date(skipped.ms).toISOString()).toBe("2018-11-04T03:00:00.000Z");
    expect(skipped?.offset).toBe(-180);
    for (const { ms, offset } of stops) expect((ms + offset * MINUTE) % DAY).toBe(0);
    expect(offsets(stops)).toEqual([-180, -180, -120]);
  });
});

it("asks enough days just after midnight, ten days after the clocks went forward", () => {
  inZone("Europe/Berlin", () => {
    // 00:30 summer time on 8 April 2026 is still the day before on the winter clock of the server.
    const now = new Date(2026, 3, 8, 0, 30).getTime();
    const stops = midnights(now, 20);
    expect(new Set(offsets(stops))).toEqual(new Set([60, 120]));
    const runs = stops.slice(0, -1).map(({ ms }) => ms + 5 * MINUTE);
    runs.push(now - MINUTE);
    const asked = askings(stops, now);
    // The older offset has no day of spare, as its today is one behind this clock's.
    expect(asked.find(({ offset }) => offset === 60)?.days).toBe(
      Math.floor((now + 60 * MINUTE) / DAY) - serverDayOf(stops, 60) + 2,
    );
    // Every run is counted on the day it happened, nothing is lost or counted twice.
    const counted = perDay(stops, runs, now);
    expect(counted.slice(0, -1).every((count) => count === 1)).toBe(true);
    expect(counted.at(-1)).toBe(2);
    expect(counted.reduce((total, count) => total + count, 0)).toBe(runs.length);
  });
});

const serverDayOf = (stops: Stop[], offset: number) =>
  Math.min(
    ...stops
      .filter((stop) => stop.offset === offset)
      .map((stop) => Math.floor((stop.ms + offset * MINUTE) / DAY)),
  );

it("learns the server's clock from the date of its answers", () => {
  const browser = Date.now();
  expect(Math.abs(serverNow() - browser)).toBeLessThan(1000);
  // Three days ahead, answered within a tenth of a second.
  const server = new Date(browser + 3 * DAY).toUTCString();
  noteServerDate(server, browser - 100, browser);
  expect(Math.abs(serverNow() - (browser + 3 * DAY))).toBeLessThan(2000);
  // A missing or broken date changes nothing.
  noteServerDate(null, browser, browser);
  noteServerDate("soon", browser, browser);
  expect(serverNow() - Date.now()).toBeGreaterThan(2 * DAY);
});

it("keeps the clock when an answer differs by less than its doubt", () => {
  const base = Date.UTC(2026, 5, 1, 12, 0, 0);
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(base);
  // Ten seconds ahead, answered instantly: ten and a half with the half second of the date.
  noteServerDate(new Date(base + 10_000).toUTCString(), base, base);
  expect(serverNow()).toBe(base + 10_500);
  // The same date asked 700 ms later estimates 9.8 s, within the second of doubt: nothing moves.
  noteServerDate(new Date(base + 10_000).toUTCString(), base + 700, base + 700);
  expect(serverNow()).toBe(base + 10_500);
  // 1.5 s later is beyond the doubt: the clock follows.
  noteServerDate(new Date(base + 10_000).toUTCString(), base + 1500, base + 1500);
  expect(serverNow()).toBe(base + 9000);
});

it("replaces a slow first answer by a fast one that disagrees beyond its doubt", () => {
  const base = Date.UTC(2026, 5, 1, 12, 0, 0);
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(base);
  // Six seconds to answer: the date may be written anywhere in them, here at the start.
  noteServerDate(new Date(base).toUTCString(), base, base + 6000);
  expect(serverNow()).toBe(base - 2500);
  // A fast answer says the clocks agree. Its estimate is 3 s off, more than its doubt of 1 s.
  noteServerDate(new Date(base).toUTCString(), base, base);
  expect(serverNow()).toBe(base + 500);
});
