import { expect, test } from "bun:test";
import type { Rating } from "~/shared/server/code";
import type { ChangedFile } from "./change-parts";
import { changedFile } from "./fake-files";
import { nextToRead, reasonsOf, riskIn, stagesOf } from "./reading-order";

const file = changedFile;
const risky = (path: string, more: Partial<ChangedFile>) => file(path, { isAtRisk: true, ...more });
const pathsOf = (files: ChangedFile[]) => stagesOf(files).map((s) => s.files.map((f) => f.path));

test("what can break is read first, then the code, then what only needs a skim", () => {
  expect(
    pathsOf([
      file("a.test.ts", { kind: "tests", add: 900 }),
      file("code.ts"),
      risky("used.ts", { uses: 4 }),
      file("lock.yaml", { kind: "generated" }),
    ]),
  ).toEqual([["used.ts"], ["code.ts"], ["a.test.ts", "lock.yaml"]]);
});

test("of what can break, a migration out of order is first, then the most used, and what you viewed is last", () => {
  const files = [
    risky("untested.ts", { untested: 3 }),
    risky("done.ts", { uses: 90, viewed: true }),
    risky("some.ts", { uses: 4 }),
    risky("most.ts", { uses: 67 }),
    risky("late.sql", { isBackdated: true }),
  ];
  expect(pathsOf(files)[0]).toEqual(["late.sql", "most.ts", "some.ts", "untested.ts", "done.ts"]);
});

test("a large change groups its tests, docs and generated files, and a small one names them", () => {
  const tests = Array.from({ length: 4 }, (_, i) => file(`${i}.test.ts`, { kind: "tests" }));
  const code = Array.from({ length: 8 }, (_, i) => file(`${i}.ts`));
  expect(stagesOf([...tests, ...code])[2]?.groups.map((g) => [g.name, g.files.length])).toEqual([["Tests", 4]]);
  expect(stagesOf(tests)[2]?.groups).toEqual([]);
});

test("reading goes on at the first file on the list you haven't viewed, of those the file list shows", () => {
  const files = [risky("seen.ts", { uses: 9, viewed: true }), risky("hidden.ts", { uses: 3 }), file("next.ts")];
  expect(nextToRead(stagesOf(files), (p) => p !== "hidden.ts")).toBe("next.ts");
  expect(nextToRead(stagesOf([file("seen.ts", { viewed: true })]), () => true)).toBeNull();
});

test("a reason names what is used only where the count is that name's own", () => {
  const rating = {
    risks: [{ kind: "callers", name: "LiveEvent", path: "types.rs", line: 1, removed: false, uses: 67, others: 0 }],
  } as unknown as Rating;
  const said = (f: ChangedFile) => reasonsOf(f, rating).map((r) => `${r.n} ${r.words}`);
  expect(said(risky("types.rs", { uses: 67, untested: 2 }))).toEqual(["67 places use LiveEvent", "2 untested"]);
  expect(said(risky("types.rs", { uses: 70 }))).toEqual(["70 places use it"]);
  expect(said(risky("live.rs", { uses: 1 }))).toEqual(["1 place uses it"]);
});

test("13,000 files, each with a risk, are each told their reason and place by path", () => {
  const n = 13_000;
  const files = Array.from({ length: n }, (_, i) => risky(`src/${i}.ts`, { uses: i % 7 }));
  const risks = files.flatMap((f, i) => [
    { kind: "found", path: f.path, line: 1 },
    { kind: "callers", name: `f${i}`, path: f.path, line: i + 2, removed: false, uses: f.uses, others: 0 },
  ]);
  const rating = { risks } as unknown as Rating;
  const named = files.filter((f) => f.uses).map((f) => reasonsOf(f, rating)[0]?.words ?? "");
  expect(named.length).toBe(files.filter((f) => f.uses).length);
  expect(named.every((words) => /uses? f\d+$/.test(words))).toBe(true);
  expect(files.every((f, i) => (riskIn(f.path, rating) as { line?: number } | undefined)?.line === i + 2)).toBe(true);
  const shown = new Set(files.slice(n - 1).map((f) => f.path));
  expect(nextToRead(stagesOf(files), (path) => shown.has(path))).toBe(files[n - 1]?.path ?? null);
});
