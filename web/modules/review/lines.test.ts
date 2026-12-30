import { expect, test } from "bun:test";
import { type FileDiffMetadata, parsePatchFiles } from "@pierre/diffs";
import {
  changeAt,
  changedLines,
  changeRuns,
  diffLineAt,
  firstInRange,
  holdsLine,
  inTreeOrder,
  revertAt,
  rowIndexOf,
  rows,
  rowsBetween,
  rowText,
  textOfLines,
} from "./lines";

const parsedFile = (patch: string): FileDiffMetadata => {
  const file = parsePatchFiles(patch)[0]?.files[0];
  if (!file) throw new Error("expected the patch to parse to a file");
  return file;
};

test("rows walk context, deletions then additions with the right line numbers", () => {
  const file = {
    hunks: [
      {
        deletionStart: 1,
        additionStart: 1,
        hunkContent: [
          { type: "context", lines: 2 },
          { type: "change", deletions: 1, additions: 2 },
          { type: "context", lines: 1 },
        ],
      },
    ],
  } as unknown as FileDiffMetadata;
  const got = rows(file).map((r) => `${r.side[0]}${r.line}${r.changeStart ? "*" : ""}`);
  expect(got).toEqual(["a1", "a2", "d3*", "a3", "a4", "a5"]);
  // The same change as runs, for the minimap: each side's lines, first to last.
  expect(changeRuns(file)).toEqual([
    { side: "deletions", start: 3, end: 3 },
    { side: "additions", start: 3, end: 4 },
  ]);
});

test("full rows fill the unchanged lines around hunks", () => {
  const file = {
    isPartial: false,
    additionLines: Array.from({ length: 8 }, (_, i) => `l${i + 1}`),
    hunks: [{ deletionStart: 3, additionStart: 3, hunkContent: [{ type: "change", deletions: 1, additions: 1 }] }],
  } as unknown as FileDiffMetadata;
  const got = rows(file, true).map((r) => `${r.side[0]}${r.line}`);
  expect(got).toEqual(["a1", "a2", "d3", "a3", "a4", "a5", "a6", "a7", "a8"]);
  expect(rows(file).map((r) => `${r.side[0]}${r.line}`)).toEqual(["d3", "a3"]);
});

test("a changed symbol jumps to its edit inside the span", () => {
  const edits = [5329, 25501, 25513, 25525, 31411];
  expect(firstInRange(edits, 25333, 30000)).toBe(25501);
  expect(firstInRange(edits, 30122, 34000)).toBe(31411);
  expect(firstInRange(edits, 25502, 25512)).toBeUndefined();
});

test("inTreeOrder puts folders first at each level, keeping folders together", () => {
  const paths = [
    "b.ts",
    "src/z.ts",
    "a.md",
    "src/lib/x.ts",
    "src/a.ts",
    "docs/readme.md",
    "src/lib/a10.ts",
    "src/lib/a2.ts",
  ];
  expect(names(inTreeOrder(paths.map((name) => ({ name }))))).toEqual([
    "docs/readme.md",
    "src/lib/a2.ts",
    "src/lib/a10.ts",
    "src/lib/x.ts",
    "src/a.ts",
    "src/z.ts",
    "a.md",
    "b.ts",
  ]);
});

test("inTreeOrder handles the names that crashed the tree", () => {
  // "Builder input must be sorted before appendPaths()": localeCompare put floor-data.ts first.
  const paths = [
    "apps/cell/src/Floor3D.tsx",
    "apps/cell/src/floor-data.ts",
    "apps/cell/src/Floor.tsx",
    "a10.ts",
    "a2.ts",
  ];
  expect(names(inTreeOrder(paths.map((name) => ({ name }))))).toEqual([
    "apps/cell/src/Floor3D.tsx",
    "apps/cell/src/floor-data.ts",
    "apps/cell/src/Floor.tsx",
    "a2.ts",
    "a10.ts",
  ]);
});

const names = (files: { name: string }[]) => files.map((f) => f.name);

test("inTreeOrder keeps one entry for a path given twice, so the tree never throws on it", () => {
  const files = [
    { name: "notes.md", kind: "deleted" },
    { name: "keep.md", kind: "changed" },
    { name: "notes.md", kind: "new" },
  ];
  expect(inTreeOrder(files)).toEqual([
    { name: "keep.md", kind: "changed" },
    { name: "notes.md", kind: "deleted" },
  ]);
});

test("revertAt gives each change's base lines back between its context, from the new side", () => {
  const patch = [
    "diff --git a/f.ts b/f.ts",
    "--- a/f.ts",
    "+++ b/f.ts",
    "@@ -1,8 +1,8 @@",
    " a",
    " b",
    "-old",
    "+new",
    " c",
    " d",
    "-gone",
    " e",
    " f",
    "+added",
    "",
  ].join("\n");
  const file = parsedFile(patch);
  expect(revertAt(file, { side: "additions", line: 3 })).toEqual({
    start: 1,
    expect: ["a", "b", "new", "c", "d"],
    put: ["a", "b", "old", "c", "d"],
  });
  // Removed only: reached on its red line, it comes back between its context.
  expect(revertAt(file, { side: "deletions", line: 6 })).toEqual({
    start: 4,
    expect: ["c", "d", "e", "f"],
    put: ["c", "d", "gone", "e", "f"],
  });
  // Added only, at the end: it goes.
  expect(revertAt(file, { side: "additions", line: 8 })).toEqual({
    start: 6,
    expect: ["e", "f", "added"],
    put: ["e", "f"],
  });
  expect(revertAt(file, { side: "additions", line: 1 })).toBeNull();
});

// GitLab's own counts for these lines, read from a merge request's diff: five lines removed at
// old 357-361 where the new side stands at 357, then one added, new 357, where the old stands at 362.
test("a line of the diff is counted as a host's diff page counts it, and one outside the hunks isn't one", () => {
  const file = {
    isPartial: true,
    hunks: [
      {
        deletionStart: 355,
        additionStart: 355,
        hunkContent: [
          { type: "context", lines: 2 },
          { type: "change", deletions: 5, additions: 1 },
          { type: "context", lines: 1 },
        ],
      },
    ],
  } as unknown as FileDiffMetadata;
  expect(diffLineAt(file, { side: "additions", line: 356 })).toEqual({ old: 356, new: 356 });
  expect(diffLineAt(file, { side: "deletions", line: 357 })).toEqual({ old: 357, new: 357 });
  expect(diffLineAt(file, { side: "deletions", line: 361 })).toEqual({ old: 361, new: 357 });
  expect(diffLineAt(file, { side: "additions", line: 357 })).toEqual({ old: 362, new: 357 });
  // The context after: the new side is four lines behind the old.
  expect(diffLineAt(file, { side: "additions", line: 358 })).toEqual({ old: 362, new: 358 });
  expect(diffLineAt(file, { side: "deletions", line: 362 })).toEqual({ old: 362, new: 358 });
  // Lines the whole file shows, not the diff.
  expect(diffLineAt(file, { side: "additions", line: 10 })).toBeNull();
  expect(diffLineAt(file, { side: "additions", line: 359 })).toBeNull();
});

test("a selection copies the rows between its ends as the view shows them, with each row's text", () => {
  const patch = [
    "diff --git a/f.ts b/f.ts",
    "--- a/f.ts",
    "+++ b/f.ts",
    "@@ -1,4 +1,4 @@",
    " a",
    "-old",
    "+new",
    " c",
    " d",
    "",
  ].join("\n");
  const file = parsedFile(patch);
  const text = (
    column: "old" | "new" | "both",
    from: number,
    to: number,
    side: "additions" | "deletions" = "additions",
  ) =>
    rowsBetween(file, false, { side, line: from }, { side: "additions", line: to }, column)
      ?.map((r) => rowText(file, r))
      .join("|");
  // The unified view shows the removed line between: it is copied too, from either end.
  expect(text("both", 1, 4)).toBe("a|old|new|c|d");
  expect(text("both", 4, 1)).toBe("a|old|new|c|d");
  // The split view's new column has no removed line, and its old column no added one.
  expect(text("new", 1, 4)).toBe("a|new|c|d");
  // A selection begun on an unchanged line in the old column starts there.
  expect(text("old", 1, 3, "deletions")).toBe("a|old|c");
  expect(rowsBetween(file, false, { side: "additions", line: 99 }, { side: "additions", line: 1 }, "both")).toBeNull();
  // One side's lines, for Copy lines: all from the diff, or null when some are folded away.
  expect(textOfLines(file, "additions", 1, 3)).toBe("a\nnew\nc");
  expect(textOfLines(file, "deletions", 2, 2)).toBe("old");
  expect(textOfLines(file, "additions", 3, 99)).toBeNull();
});

test("the change a point is in counts from the top, and a point above the first is in none", () => {
  const file = {
    hunks: [
      {
        deletionStart: 1,
        additionStart: 1,
        hunkContent: [
          { type: "context", lines: 1 },
          { type: "change", deletions: 1, additions: 1 },
          { type: "context", lines: 2 },
          { type: "change", deletions: 0, additions: 2 },
        ],
      },
    ],
  } as unknown as FileDiffMetadata;
  const r = rows(file);
  expect(changeAt(r, { side: "additions", line: 1 })).toEqual({ at: 0, of: 2 });
  expect(changeAt(r, { side: "additions", line: 2 })).toEqual({ at: 1, of: 2 });
  expect(changeAt(r, { side: "additions", line: 3 })).toEqual({ at: 1, of: 2 });
  expect(changeAt(r, { side: "additions", line: 6 })).toEqual({ at: 2, of: 2 });
  expect(changeAt(r, null)).toEqual({ at: 0, of: 2 });
});

test("rows are read once for a file, apart at its hunks and whole", () => {
  const file = {
    isPartial: false,
    additionLines: ["a\n", "b\n", "c\n", "d\n"],
    hunks: [{ deletionStart: 3, additionStart: 3, hunkContent: [{ type: "change", deletions: 0, additions: 1 }] }],
  } as unknown as FileDiffMetadata;
  expect(rows(file)).toBe(rows(file));
  expect(rows(file).map((r) => r.line)).toEqual([3]);
  expect(rows(file, true)).toBe(rows(file, true));
  expect(rows(file, true).map((r) => r.line)).toEqual([1, 2, 3, 4]);
});

test("in a file of 100,000 changed lines a line is found by its number, and its text read without the rest", () => {
  const n = 100_000;
  const additionLines = Array.from({ length: n }, (_, i) => `new ${i + 1}\n`);
  const deletionLines = Array.from({ length: n }, (_, i) => `old ${i + 1}\n`);
  // Every other line changed: 50,000 hunks' worth of parts in one hunk.
  const hunkContent = Array.from({ length: n / 2 }, (_, i) => [
    { type: "context", lines: 1, additionLineIndex: 2 * i, deletionLineIndex: 2 * i },
    { type: "change", deletions: 1, additions: 1, additionLineIndex: 2 * i + 1, deletionLineIndex: 2 * i + 1 },
  ]).flat();
  const file = {
    name: "big.ts",
    hunks: [{ deletionStart: 1, additionStart: 1, hunkContent }],
    additionLines,
    deletionLines,
    isPartial: true,
  } as unknown as FileDiffMetadata;
  const all = rows(file);
  expect(all.length).toBe(n + n / 2);
  for (let line = 1; line <= n; line += 997) {
    expect(all[rowIndexOf(all, { side: "additions", line })]?.line).toBe(line);
    expect(textOfLines(file, "additions", line, line)).toBe(`new ${line}`);
  }
  expect(rowIndexOf(all, { side: "deletions", line: 1 })).toBe(-1);
  expect(textOfLines(file, "deletions", 2, 4)).toBeNull();
  expect(textOfLines(file, "deletions", 2, 2)).toBe("old 2");
  const { added, removed } = changedLines(file);
  expect([added.length, removed.length]).toEqual([n / 2, n / 2]);
  expect(holdsLine(added, n)).toBe(true);
  expect(holdsLine(added, n - 1)).toBe(false);
});

test("a 100,000-line file shown whole holds its hunks' rows once, and finds changes and selections by halving", () => {
  const n = 100_000;
  const additionLines = Array.from({ length: n }, (_, i) => `line ${i + 1}\n`);
  // A one-line change every 1,000 lines: 100 hunks, the rest unchanged.
  const hunks = Array.from({ length: n / 1000 }, (_, k) => {
    const line = k * 1000 + 500;
    return {
      deletionStart: line,
      additionStart: line,
      hunkContent: [{ type: "change", deletions: 1, additions: 1, deletionLineIndex: k, additionLineIndex: line - 1 }],
    };
  });
  const file = {
    isPartial: false,
    additionLines,
    deletionLines: hunks.map((_, k) => `old ${k}\n`),
    hunks,
  } as unknown as FileDiffMetadata;
  const atHunks = rows(file);
  const whole = rows(file, true);
  expect(whole.length).toBe(n + n / 1000);
  const shared = new Set(atHunks);
  expect(whole.filter((r) => shared.has(r)).length).toBe(atHunks.length);
  expect(changeAt(whole, { side: "additions", line: n })).toEqual({ at: n / 1000, of: n / 1000 });
  expect(changeAt(whole, { side: "additions", line: 1 })).toEqual({ at: 0, of: n / 1000 });
  expect(changeAt(whole, { side: "additions", line: 50_500 })).toEqual({ at: 51, of: n / 1000 });
  const from = { side: "additions" as const, line: 99_990 };
  const to = { side: "additions" as const, line: 99_999 };
  const picked = rowsBetween(file, true, from, to, "new");
  expect(picked?.map((r) => rowText(file, r))).toEqual(Array.from({ length: 10 }, (_, i) => `line ${99_990 + i}`));
  expect(textOfLines(file, "additions", 70_001, 70_002)).toBe("line 70001\nline 70002");
});
