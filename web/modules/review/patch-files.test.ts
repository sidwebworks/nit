import { expect, test } from "bun:test";
import { parsePatchFiles, processFile } from "@pierre/diffs";
import { stats } from "./lines";
import { countsOf, PatchParts, patchParts, plainHeader } from "./patch-files";

function firstOf<T>(items: readonly T[]): T {
  const first = items[0];
  if (first === undefined) throw new Error("expected at least one item");
  return first;
}

/** The files of a patch as the page reads them from the server's list, the patch sent with it. */
const filesOf = (patch: string) =>
  new PatchParts(
    patchParts(patch).map(({ text: _, ...file }) => file),
    "k",
    patch,
  ).files;

const PATCH = `diff --git a/src/a.ts b/src/a.ts
index 1111111..2222222 100644
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,3 +1,4 @@ export function a() {
 one
-two
+deux
+--not a header
 three
@@ -10,2 +11,2 @@
 ten
-eleven
\\ No newline at end of file
+onze
\\ No newline at end of file
diff --git a/added.md b/added.md
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/added.md
@@ -0,0 +1,2 @@
+# Hi
++++ not a header either
diff --git a/empty.txt b/empty.txt
new file mode 100644
index 0000000..e69de29
diff --git a/gone.rs b/gone.rs
deleted file mode 100755
index 4444444..0000000
--- a/gone.rs
+++ /dev/null
@@ -1,2 +0,0 @@
-fn main() {}
--- not a header
diff --git a/old/name.ts b/new/name.ts
similarity index 90%
rename from old/name.ts
rename to new/name.ts
index 5555555..6666666 100644
--- a/old/name.ts
+++ b/new/name.ts
@@ -1 +1 @@
-x
+y
diff --git a/moved.ts b/elsewhere/moved.ts
similarity index 100%
rename from moved.ts
rename to elsewhere/moved.ts
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/logo.png b/logo.png
index 7777777..8888888 100644
Binary files a/logo.png and b/logo.png differ
diff --git "a/caf\\303\\251.txt" "b/caf\\303\\251.txt"
index 9999999..aaaaaaa 100644
--- "a/caf\\303\\251.txt"
+++ "b/caf\\303\\251.txt"
@@ -1 +1 @@
-a
+b
diff --git a/with space.ts b/with space.ts
index bbbbbbb..ccccccc 100644
--- a/with space.ts
+++ b/with space.ts
@@ -1 +1 @@
-a\r
+b\r
`;

test("files read lazily are the files Pierre parses whole, counts included", () => {
  const whole = parsePatchFiles(PATCH)
    .flatMap((p) => p.files)
    .map((f) => (f.type === "new" || f.type === "deleted" ? { ...f, isPartial: false } : f));
  const lazy = filesOf(PATCH);
  expect(lazy.map((f) => countsOf(f))).toEqual(whole.map((f) => stats(f)));
  // Reading a field parses the hunks; the cache keys are ours.
  expect(lazy.map((f) => ({ ...f, cacheKey: undefined }))).toEqual(whole.map((f) => ({ ...f, cacheKey: undefined })));
  expect(lazy.map((f) => f.cacheKey)).toEqual(whole.map((_, i) => `pk-${i}`));
});

test("a plain header reads as Pierre reads it, and any other is left to Pierre", () => {
  const headers = PATCH.split(/(?=^diff --git)/m).map((part) => part.slice(0, part.indexOf("\n@@ ") + 1 || undefined));
  const read = headers.map((h) => plainHeader(h, "k"));
  expect(read.map((f) => f?.name ?? null)).toEqual([
    "src/a.ts",
    "added.md",
    null, // no ---/+++ lines
    "gone.rs",
    null, // a rename
    null,
    null, // a mode change
    null, // binary
    null, // quoted
    "with space.ts",
  ]);
  headers.forEach((h, i) => {
    if (read[i]) expect(read[i]).toEqual(processFile(h, { cacheKey: "k", isGitDiff: true }) as never);
  });
});

test("a file's hunks are parsed once, when first read, and can be written", () => {
  const file = firstOf(filesOf(PATCH));
  const hunks = file.hunks;
  expect(hunks).toHaveLength(2);
  expect(file.hunks).toBe(hunks);
  file.additionLines = ["replaced"];
  expect(file.additionLines).toEqual(["replaced"]);
  expect(file.hunks).toBe(hunks);
});

test("a file read before its part came reads as its header, and is made again once the part is in", () => {
  const list = patchParts(PATCH);
  const parts = new PatchParts(
    list.map(({ text: _, ...file }) => file),
    "k",
    null,
  );
  const first = firstOf(parts.files);
  expect(parts.complete).toBe(false);
  expect(parts.lacking([first, parts.files[1]])).toEqual([0, 1]);
  expect(first.hunks).toEqual([]);
  expect(parts.arrived().size).toBe(0);
  parts.add(0, firstOf(list).text);
  const again = parts.arrived().get(first);
  expect(again?.hunks).toHaveLength(2);
  expect(again?.name).toBe("src/a.ts");
  // A whole patch that isn't the list's is refused.
  expect(parts.addWhole(PATCH.replace("src/a.ts", "src/z.ts"))).toBe(false);
  expect(parts.addWhole(PATCH)).toBe(true);
  expect(parts.complete).toBe(true);
});

test("a file's part can be let go, and asked for and parsed again", () => {
  const list = patchParts(PATCH);
  const parts = new PatchParts(
    list.map(({ text: _, ...file }) => file),
    "k",
    null,
  );
  const first = firstOf(parts.files);
  expect(parts.forget(first)).toBe(false);
  parts.add(0, firstOf(list).text);
  expect(first.hunks).toHaveLength(2);
  expect(parts.complete).toBe(false);
  expect(parts.forget(first)).toBe(true);
  expect(parts.forget(first)).toBe(false);
  expect(parts.lacking([first])).toEqual([0]);
  expect(first.hunks).toEqual([]);
  expect(parts.arrived().size).toBe(0);
  parts.add(0, firstOf(list).text);
  expect(first.hunks).toHaveLength(2);
  // The whole patch puts back every part let go.
  expect(parts.addWhole(PATCH)).toBe(true);
  expect(parts.complete).toBe(true);
  expect(parts.forget(first)).toBe(true);
  expect(parts.complete).toBe(false);
  parts.addWhole(PATCH);
  expect(parts.complete).toBe(true);
});

test("a file let go, read before its part comes back, is made again when the part arrives", () => {
  const list = patchParts(PATCH);
  const parts = new PatchParts(
    list.map(({ text: _, ...file }) => file),
    "k",
    null,
  );
  const first = firstOf(parts.files);
  parts.add(0, firstOf(list).text);
  expect(first.hunks).toHaveLength(2);
  parts.forget(first);
  expect(first.hunks).toEqual([]);
  parts.add(0, firstOf(list).text);
  const again = parts.arrived().get(first);
  expect(again?.hunks).toHaveLength(2);
  expect(again?.name).toBe("src/a.ts");
});
