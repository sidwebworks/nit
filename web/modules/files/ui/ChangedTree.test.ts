import { expect, test } from "bun:test";
import { fileURLToPath } from "node:url";
import { samePaths } from "./ChangedTree";
import { foldersOf } from "./tree-parts";

test("the same paths in the same order don't reset the tree", () => {
  const paths = ["a.ts", "b.ts"];
  expect(samePaths(paths, [...paths])).toBe(true);
  expect(samePaths(paths, ["b.ts", "a.ts"])).toBe(false);
  expect(samePaths(paths, ["a.ts"])).toBe(false);
});

test("every folder of the files, each once and the deepest first", () => {
  const folders = foldersOf(["a/b/c/one.ts", "a/b/two.ts", "a/three.ts", "d/four.ts", "five.ts"]);
  expect([...folders].sort()).toEqual(["a", "a/b", "a/b/c", "d"]);
  expect(folders.indexOf("a/b/c")).toBeLessThan(folders.indexOf("a/b"));
  expect(folders.indexOf("a/b")).toBeLessThan(folders.indexOf("a"));
});

// patches/@pierre%2Ftrees: with this rule in it, Chrome styles the whole page again whenever an
// element is added anywhere. An upgrade of the tree must keep the patch, or no longer need it.
test("the tree's styles don't have the rule that restyles the page", async () => {
  const styles = new URL("style.js", import.meta.resolve("@pierre/trees"));
  const text = await Bun.file(fileURLToPath(styles)).text();
  expect(text).toContain("[data-item-flattened-subitems]");
  expect(text).not.toContain("& [data-item-flattened-subitems]:not(:has(input))");
});
