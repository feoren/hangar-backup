import { expect, it } from "vitest";

import cargo from "../../Cargo.toml?raw";
import manifest from "../package.json";
import { CHANGELOG } from "./changelog";
import { release } from "./format";
import { LANGUAGES } from "./i18n";

const parts = (version: string) => version.split(".").map(Number);

it("says the same version everywhere, and something new about it", () => {
  const rust = /^version = "([^"]+)"/m.exec(cargo)?.[1];
  expect(manifest.version).toBe(rust);
  // The commit of a release names the build number too: X.Y.Z+Build.
  expect(CHANGELOG[0]?.version).toBe(rust?.split("+")[0]);
});

it("keeps the newest version first and only that one without a date", () => {
  const versions = CHANGELOG.map(({ version }) => parts(version));
  const order = (one: number[], other: number[]) =>
    one.map((part, index) => (other[index] ?? 0) - part).find((step) => step !== 0) ?? 0;
  expect(versions).toEqual([...versions].sort(order));
  for (const { date } of CHANGELOG.slice(1)) expect(date).toMatch(/^\d{4}-\d{2}-\d{2}$/);
});

it("has every line in every language", () => {
  for (const item of CHANGELOG.flatMap(({ items }) => items)) {
    for (const language of LANGUAGES) expect(item[language].trim()).not.toBe("");
  }
});

it("leaves the build out of what it compares", () => {
  expect(release("0.2.0-57")).toBe("0.2.0");
  expect(release("0.2.0")).toBe("0.2.0");
});
