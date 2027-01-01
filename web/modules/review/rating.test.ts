import { expect, test } from "bun:test";
import type { Rating } from "~/shared/server/code";
import { areasLine, levelLabel, parts, readLine, riskChip, riskLine, riskWhy } from "./rating";

const rating = (over: Partial<Rating> = {}): Rating => ({
  level: "medium",
  minutes: 40,
  read: 412,
  files: 14,
  total: 1980,
  tests: 290,
  docs: 0,
  reformatted: 68,
  generated: 1210,
  areas: ["payments"],
  risks: [],
  atRisk: [],
  ...over,
});

test("the breakdown says the code to read, or why there is none", () => {
  expect(readLine(rating())).toBe("412 lines to read in 14 files");
  expect(readLine(rating({ read: 1, files: 1 }))).toBe("1 line to read in 1 file");
  expect(readLine(rating({ read: 0, files: 0 }))).toBe("No code to read");
  expect(readLine(rating({ read: 0, files: 0, total: 0 }))).toBe("No changes");
});

test("areas are named only when there are several", () => {
  expect(areasLine(["api"])).toBeNull();
  expect(areasLine(["api", "web"])).toBe("2 areas: api and web");
  expect(areasLine(["a", "b", "c", "d"])).toBe("4 areas: a, b, c and d");
  expect(areasLine(["a", "b", "c", "d", "e"])).toBe("5 areas: a, b, c and 2 more");
});

test("the bar leaves out what the change has none of, code to read first", () => {
  expect(parts(rating()).map((p) => p.key)).toEqual(["read", "tests", "reformatted", "generated"]);
});

test("each risk has a chip and a line", () => {
  const callers = { kind: "callers", name: "pay", path: "a.ts", line: 3, removed: false, uses: 6, others: 0 } as const;
  expect(riskChip(callers)).toBe("6 uses elsewhere");
  expect(riskLine(callers)).toBe("pay changed, and 6 places outside this change use it");
  expect(riskLine({ ...callers, removed: true, uses: 1, others: 2 })).toBe(
    "pay is gone, but 1 place outside this change still uses it",
  );
  expect(riskWhy({ ...callers, others: 2 })).toContain("2 more changed names are used outside it too.");
  const found = {
    kind: "found",
    said: "total drops the cents.",
    path: "a.ts",
    line: 3,
    side: "additions",
    count: 1,
  } as const;
  expect(riskChip({ ...found, count: 2 })).toBe("2 found by AI");
  expect(riskLine(found)).toBe("total drops the cents.");
  expect(riskLine({ ...found, count: 3 })).toBe("total drops the cents. And 2 more");
  const backdated = { kind: "backdated", path: "db/1_a.sql", newest: "2_b.sql" } as const;
  expect(riskChip(backdated)).toBe("migration out of order");
  expect(riskLine(backdated)).toBe("1_a.sql is dated before the newest migration");
});

test("the ring's name says what its colour does: risks found, or none", () => {
  expect(levelLabel(rating({ level: "quick", minutes: 3 }))).toBe("Quick review, no risks found");
  const backdated = { kind: "backdated", path: "db/1_a.sql", newest: "2_b.sql" } as const;
  expect(levelLabel(rating({ level: "heavy", minutes: 150, risks: [backdated] }))).toBe("Heavy review, 1 risk");
});
