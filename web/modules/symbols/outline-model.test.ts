import { expect, test } from "bun:test";
import type { Symbol as Sym } from "~/shared/server/code";
import { buildOutline, jumpTarget } from "./outline-model";

const symbol = (kind: string, name: string, line: number, endLine: number): Sym => ({
  kind,
  name,
  line,
  startCol: 0,
  endLine,
  endCol: 0,
  nameLine: line,
  nameCol: 0,
});

test("same-named methods in different classes keep separate change status", () => {
  const outline = [
    symbol("class", "A", 1, 4),
    symbol("method", "run", 2, 3),
    symbol("class", "B", 6, 9),
    symbol("method", "run", 7, 8),
  ];
  const view = buildOutline(outline, outline, [], [3]);
  expect(view.all.map((entry) => entry.status)).toEqual(["changed", "changed", null, null]);
  expect(view.all[1]?.changedTarget).toEqual({ side: "deletions", line: 3 });
  expect(view.all[3]?.changedTarget).toBeUndefined();
});

test("removing one same-named method does not hide it behind another", () => {
  const old = [
    symbol("class", "A", 1, 4),
    symbol("method", "run", 2, 3),
    symbol("class", "B", 6, 9),
    symbol("method", "run", 7, 8),
  ];
  const now = [symbol("class", "B", 1, 4), symbol("method", "run", 2, 3)];
  const view = buildOutline(now, old, [], [1, 2, 3, 4, 5]);
  expect(view.removed.map((entry) => `${entry.kind}:${entry.name}`)).toEqual(["class:A", "method:run"]);
  expect(view.all.map((entry) => entry.status)).toEqual([null, null]);
});

test("removing the first of two same-named methods preserves the second", () => {
  const old: [Sym, Sym, Sym] = [
    symbol("class", "A", 1, 8),
    symbol("method", "run", 2, 3),
    symbol("method", "run", 6, 7),
  ];
  const now = [symbol("class", "A", 1, 6), symbol("method", "run", 4, 5)];
  const view = buildOutline(now, old, [], [2, 3]);
  expect(view.removed).toEqual([old[1]]);
  expect(view.all[1]?.status).toBeNull();
});

test("children follow the surviving same-named parent", () => {
  const old: [Sym, Sym, Sym, Sym] = [
    symbol("class", "A", 1, 4),
    symbol("method", "first", 2, 3),
    symbol("class", "A", 6, 9),
    symbol("method", "second", 7, 8),
  ];
  const now = [symbol("class", "A", 1, 4), symbol("method", "second", 2, 3)];
  const view = buildOutline(now, old, [], [1, 2, 3, 4, 5]);
  expect(view.removed).toEqual([old[0], old[1]]);
  expect(view.all.map((entry) => entry.status)).toEqual([null, null]);
});

test("same-line classes keep their methods in separate scopes", () => {
  // What nit's engine outlines for "class A { run() { return 1 } } class B { run() { return 2 } }"
  // and, after, for "class B { run() { return 2 } }".
  const old: Sym[] = [
    {
      name: "A",
      kind: "class",
      line: 1,
      startCol: 0,
      endLine: 1,
      endCol: 30,
      nameLine: 1,
      nameCol: 6,
      exported: false,
    },
    { name: "run", kind: "method", line: 1, startCol: 10, endLine: 1, endCol: 28, nameLine: 1, nameCol: 10 },
    {
      name: "B",
      kind: "class",
      line: 1,
      startCol: 31,
      endLine: 1,
      endCol: 61,
      nameLine: 1,
      nameCol: 37,
      exported: false,
    },
    { name: "run", kind: "method", line: 1, startCol: 41, endLine: 1, endCol: 59, nameLine: 1, nameCol: 41 },
  ];
  const now: Sym[] = [
    {
      name: "B",
      kind: "class",
      line: 1,
      startCol: 0,
      endLine: 1,
      endCol: 30,
      nameLine: 1,
      nameCol: 6,
      exported: false,
    },
    { name: "run", kind: "method", line: 1, startCol: 10, endLine: 1, endCol: 28, nameLine: 1, nameCol: 10 },
  ];
  const view = buildOutline(now, old, [1], [1]);
  expect(view.removed.map((entry) => `${entry.kind}:${entry.name}`)).toEqual(["class:A", "method:run"]);
  expect(view.all.map((entry) => entry.status)).not.toContain("added");
});

test("deletion-only changes target the removed line on the old side", () => {
  const before = [symbol("function", "work", 1, 6)];
  const after = [symbol("function", "work", 1, 5)];
  const view = buildOutline(after, before, [], [4]);
  const entry = view.all[0];
  if (!entry) throw new Error("expected a symbol");
  expect(entry).toMatchObject({ status: "changed", changedTarget: { side: "deletions", line: 4 } });
  expect(jumpTarget(entry, "additions", true)).toEqual({ side: "deletions", line: 4 });
  expect(jumpTarget(entry, "additions", false)).toEqual({ side: "additions", line: 1 });
});

test("added lines take priority when a symbol has additions and deletions", () => {
  const before = [symbol("function", "work", 1, 6)];
  const after = [symbol("function", "work", 1, 6)];
  const view = buildOutline(after, before, [5], [4]);
  expect(view.all[0]?.changedTarget).toEqual({ side: "additions", line: 5 });
});

test("a symbol whose name changed and whose body mostly stayed is renamed, not removed and added", () => {
  // Line 2 is the name line on both sides; lines 3 to 8 are untouched.
  const old = [symbol("function", "sharedEnds", 2, 8), symbol("function", "SuggestionDiff", 10, 20)];
  const now = [symbol("function", "measureSharedEnds", 2, 8), symbol("function", "SuggestionDiff", 10, 20)];
  const view = buildOutline(now, old, [2, 12], [2, 12]);
  expect(view.removed).toEqual([]);
  expect(view.all[0]).toMatchObject({ name: "measureSharedEnds", renamedFrom: "sharedEnds", status: "changed" });
  expect(view.all[1]?.renamedFrom).toBeUndefined();
});

test("a symbol replaced by another, sharing only a closing line, is still removed and added", () => {
  // Old lines 1 to 9 are gone but for the closing brace; the new function is all new lines but it.
  const old = [symbol("function", "parseOld", 1, 10)];
  const now = [symbol("function", "parseNew", 1, 6)];
  const view = buildOutline(now, old, [1, 2, 3, 4, 5], [1, 2, 3, 4, 5, 6, 7, 8, 9]);
  expect(view.removed.map((s) => s.name)).toEqual(["parseOld"]);
  expect(view.all[0]).toMatchObject({ name: "parseNew", status: "added" });
  // And a rename never crosses kinds.
  const kinds = buildOutline([symbol("class", "Thing", 1, 5)], [symbol("function", "thing", 1, 5)], [1], [1]);
  expect(kinds.removed.map((s) => s.name)).toEqual(["thing"]);
});
