import { expect, test } from "bun:test";
import type { Draft } from "~/shared/server/wire";
import { areaOf, type ChangedFile, type FillOf, filesBy, inOrder, partsOf, stretchesOf } from "./change-parts";
import { changedFile } from "./fake-files";

const file = (path: string, add = 5, more: Partial<ChangedFile> = {}) => changedFile(path, { add, ...more });
const many = (folder: string, n: number, add = 5) =>
  Array.from({ length: n }, (_, i) => file(`${folder}/${i}.ts`, add));
const fill: FillOf = (f) => (f.viewed ? "viewed" : f.isAtRisk ? "risk" : f.kind === "read" ? "read" : "aside");

test("a file's part of the codebase is its package where there are several, else its first folder", () => {
  expect(areaOf("crates/nit-app/src/store.rs")).toBe("nit-app");
  expect(areaOf("packages/ui/index.ts")).toBe("ui");
  expect(areaOf("web/ai/Ask.tsx")).toBe("web");
  expect(areaOf("README.md")).toBe("Top folder");
});

test("the part with the most lines is first", () => {
  const parts = partsOf([...many("web", 8), ...many("crates/nit/src", 4, 100)], fill);
  expect(parts.map((p) => [p.name, p.files.length, p.lines])).toEqual([
    ["nit", 4, 400],
    ["web", 8, 40],
  ]);
});

test("a part with over half of the lines is told apart by its folders, and says whose they are", () => {
  const web = [...many("web/ai", 4, 100), ...many("web/ui", 4, 80), file("web/main.ts", 20)];
  const parts = partsOf([...web, ...many("crates/nit/src", 4, 30)], fill);
  expect(parts.map((p) => [p.name, p.lines])).toEqual([
    ["web/ai", 400],
    ["web/ui", 320],
    ["nit", 120],
    ["web", 20],
  ]);
});

test("a change in one part is told apart by the folders in it", () => {
  const parts = partsOf([...many("src/pay", 6), ...many("src/cart", 5), file("src/main.ts")], fill);
  expect(parts.map((p) => p.name)).toEqual(["pay", "cart", "src"]);
});

test("a few files, or files no folder tells apart, are in no part", () => {
  expect(partsOf([file("web/a.ts"), file("crates/nit/b.rs")], fill)).toEqual([]);
  expect(partsOf(many("src/pay", 30), fill)).toEqual([]);
});

test("what to look closely at is read first, then the largest, and what you viewed is last", () => {
  const files = [
    file("done.ts", 900, { viewed: true }),
    file("spec.ts", 500, { kind: "tests" }),
    file("small.ts", 5),
    file("large.ts", 50),
    file("risky.ts", 1, { isAtRisk: true }),
  ];
  expect(inOrder(files, fill).map((f) => f.path)).toEqual(["risky.ts", "large.ts", "small.ts", "spec.ts", "done.ts"]);
});

test("small files drawn alike share a stretch of the bar, and none of its lines are lost", () => {
  const files = [file("large.ts", 600), ...many("small", 20, 5), file("done.ts", 5, { viewed: true })];
  const stretches = stretchesOf(files, 1000, fill);
  expect(stretches.map((s) => [s.fill, s.files.length, s.lines])).toEqual([
    ["read", 1, 600],
    ["read", 20, 100],
    ["viewed", 1, 5],
  ]);
});

test("13,000 small files drawn alike become one stretch each kind, in order, with every line kept", () => {
  const files = many("src", 13_000, 1).map((f, i) => ({ ...f, viewed: i % 2 === 0 }));
  const ordered = inOrder(files, fill);
  expect(ordered.slice(-1)[0].viewed).toBe(true);
  const stretches = stretchesOf(ordered, 1_000_000, fill);
  expect(stretches.map((s) => [s.fill, s.files.length])).toEqual([
    ["read", 6_500],
    ["viewed", 6_500],
  ]);
  expect(stretches.reduce((sum, s) => sum + s.lines, 0)).toBe(ordered.reduce((sum, f) => sum + f.add + f.del, 0));
});

test("the list's filters keep the files not viewed, with a finding to answer, or with a comment", () => {
  const draft = (path: string, proposal: Partial<Draft["proposal"]> | null = null) => ({ path, proposal }) as Draft;
  const by = filesBy({
    shown: ["viewed.ts", "mine.ts", "found.ts", "dismissed.ts", "thread.ts", "resolved.ts", "scanned.ts"],
    viewed: new Set(["viewed.ts"]),
    drafts: [draft("mine.ts"), draft("found.ts", {}), draft("dismissed.ts", { dismissed: true })],
    threads: [
      { path: "thread.ts", resolved: false },
      { path: "resolved.ts", resolved: true },
    ],
    findings: [{ path: "scanned.ts" }],
  });
  expect(by.all).toHaveLength(7);
  expect(by.unviewed).not.toContain("viewed.ts");
  expect(by.unviewed).toHaveLength(6);
  // A finding of the co-review's is not your comment until you accept it.
  expect(by.findings).toEqual(["found.ts", "scanned.ts"]);
  expect(by.comments).toEqual(["mine.ts", "thread.ts"]);
});
