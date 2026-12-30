import { expect, test } from "bun:test";
import { parsePatchFiles } from "@pierre/diffs";
import { foundFiles } from "./results";

const patch = `diff --git a/a.ts b/a.ts
--- a/a.ts
+++ b/a.ts
@@ -1,4 +1,5 @@
 one
+tax two
+tax three
 four
-tax gone
 six
diff --git a/old.ts b/new.ts
similarity index 60%
rename from old.ts
rename to new.ts
--- a/old.ts
+++ b/new.ts
@@ -1,2 +1,1 @@
 keep
-tax there
`;
const parsed = parsePatchFiles(patch)[0];
if (!parsed) throw new Error("expected a parsed patch");
const files = parsed.files;
const on = (path: string, line: number) => ({ path, line, text: "tax", ranges: [], before: [], after: [] });
const was = (path: string, line: number) => ({ path, line, text: "tax", ranges: [] });
const read = (pages: Parameters<typeof foundFiles>[0]) =>
  foundFiles(pages, files).map((f) => [f.path, ...f.list.map((m) => `${m.line} ${m.change ?? "-"}`)]);

test("a removed line stands in its file where it was, and added lines are told from the rest", () => {
  const page = { matches: [on("a.ts", 5), on("a.ts", 2), on("lib.ts", 9)], removed: [was("a.ts", 3)] };
  expect(read([page])).toEqual([
    ["a.ts", "2 added", "3 removed", "5 -"],
    ["lib.ts", "9 -"],
  ]);
});

test("a file only removed lines are found in comes first, under its new name", () => {
  expect(read([{ matches: [on("a.ts", 2)], removed: [was("old.ts", 2)] }])).toEqual([
    ["new.ts", "2 removed"],
    ["a.ts", "2 added"],
  ]);
});

test("a later page adds below what is listed, and never among it", () => {
  const pages = [{ matches: [on("lib.ts", 1)], removed: [was("a.ts", 3)] }, { matches: [on("a.ts", 2)] }];
  expect(read(pages)).toEqual([
    ["a.ts", "3 removed"],
    ["lib.ts", "1 -"],
    ["a.ts", "2 added"],
  ]);
});
