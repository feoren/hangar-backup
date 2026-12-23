import { describe, expect, it } from "vitest";

import { byDay, dayName, dayStart, shortMoment } from "./days";

describe("days", () => {
  // Noon, so no change of summer time moves a day.
  const now = new Date(2026, 11, 18, 12).getTime();

  it("names today and yesterday, then the weekday and the date", () => {
    expect(dayName(new Date(2026, 11, 18, 1, 10).getTime(), now, "de")).toBe("Heute");
    expect(dayName(new Date(2026, 11, 17, 23, 59).getTime(), now, "de")).toBe("Gestern");
    expect(dayName(new Date(2026, 11, 14, 9).getTime(), now, "en")).toBe("Monday, December 14");
    expect(dayName(new Date(2025, 11, 14, 9).getTime(), now, "en")).toContain("2025");
  });

  it("names the day short in a list, and the year only of another one", () => {
    expect(shortMoment(new Date(2026, 11, 17, 13).getTime(), now, "de")).toBe("Gestern, 13:00");
    const monday = shortMoment(new Date(2026, 11, 14, 13).getTime(), now, "de");
    expect(monday).toMatch(/^Mo\., 14\. Dez\.,? 13:00$/);
    expect(shortMoment(new Date(2025, 11, 14, 13).getTime(), now, "de")).toContain("2025");
  });

  it("puts what lies on one day into one group, in its order", () => {
    const times = [
      new Date(2026, 11, 18, 9).getTime(),
      new Date(2026, 11, 18, 1).getTime(),
      new Date(2026, 11, 16, 23).getTime(),
    ];
    const groups = byDay(times, (time) => time);
    expect(groups.map(({ startMs, items }) => [startMs, items.length])).toEqual([
      [dayStart(times[0] ?? 0), 2],
      [new Date(2026, 11, 16).getTime(), 1],
    ]);
  });
});
