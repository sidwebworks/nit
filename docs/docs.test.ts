import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { defaultKeys, forSite, parsePage, slug } from "./model";
import { TOC } from "./toc";

const dir = join(import.meta.dir, "pages");
const files = readdirSync(dir)
  .filter((f) => f.endsWith(".md"))
  .map((f) => f.slice(0, -".md".length));
const listed: string[] = TOC.flatMap((g) => g.pages);
const pages = TOC.flatMap(({ group, pages }) =>
  pages.map((id) => parsePage(id, group, readFileSync(join(dir, `${id}.md`), "utf8"))),
);

const keys = defaultKeys();

describe("the pages", () => {
  test("every page in pages/ is listed once, and every listed page has its file", () => {
    expect([...listed].sort()).toEqual([...files].sort());
    expect(new Set(listed).size).toBe(listed.length);
  });

  test("each page has a title, a line on what it is for, and sections with ids of their own", () => {
    for (const page of pages) {
      expect(page.title).not.toBe("");
      expect(page.summary).not.toBe("");
      const ids = page.sections.map((s) => s.id);
      expect(new Set(ids).size).toBe(ids.length);
    }
  });

  test("a link to another page names a page that exists", () => {
    const ids = new Set<string>(listed);
    const broken = pages.flatMap((page) =>
      [...page.body.matchAll(/\]\(#([\w-]+)\)/g)].flatMap(([, to]) =>
        to !== undefined && !ids.has(to) ? [`${page.id} → ${to}`] : [],
      ),
    );
    expect(broken).toEqual([]);
  });

  test("a key a page names is an action that has one", () => {
    expect(keys.size).toBeGreaterThan(50);
    const unknown = pages.flatMap((page) =>
      [...`${page.summary}\n${page.body}`.matchAll(/`key:([^`]+)`/g)].flatMap(([, id]) =>
        id !== undefined && !keys.has(id) ? [`${page.id}: ${id}`] : [],
      ),
    );
    expect(unknown).toEqual([]);
  });
});

describe("parsePage", () => {
  test("reads the title, the line under it and the sections", () => {
    const page = parsePage(
      "x",
      "Start",
      "# Merge conflicts\n\nResolve them here.\nAll of them.\n\n## Before you merge\n\nText.\n\n## Finish or abort\n",
    );
    expect(page.title).toBe("Merge conflicts");
    expect(page.summary).toBe("Resolve them here. All of them.");
    expect(page.sections).toEqual([
      { id: "before-you-merge", title: "Before you merge" },
      { id: "finish-or-abort", title: "Finish or abort" },
    ]);
    expect(page.body.startsWith("## Before you merge")).toBe(true);
  });

  test("refuses a page without a title, or without a line on what it is for", () => {
    expect(() => parsePage("x", "Start", "Just text.")).toThrow('"x" doesn\'t start with a "# " title');
    expect(() => parsePage("x", "Start", "# Title\n\n## A section first\n")).toThrow("needs a paragraph");
  });
});

test("slug: a heading's words in lowercase, joined by dashes", () => {
  expect(slug("Regex and case")).toBe("regex-and-case");
  expect(slug("What's in `it`?")).toBe("what-s-in-it");
});

test("defaultKeys: each action's first key, as the list has it", () => {
  expect(keys.get("comment")).toBe("c");
  expect(keys.get("definition")).toBe("g d");
  expect(keys.get("sidebar")).toBe("Mod+\\");
  expect(keys.has("coreview")).toBe(false);
});

describe("forSite", () => {
  const label = (k: string) => k.replace("Mod+", "⌘");
  const known = new Map([
    ["definition", "g d"],
    ["palette", "Mod+k"],
  ]);

  test("draws keys, a sequence with then between its steps", () => {
    expect(forSite("Press `key:definition` or `kbd:Mod+k`.", known, label)).toBe(
      'Press <kbd>g</kbd> <span class="then">then</span> <kbd>d</kbd> or <kbd>⌘k</kbd>.',
    );
  });

  test("escapes a key Markdown or HTML would read, and points links at the other page's address", () => {
    expect(forSite("`kbd:<` `kbd:\\` and [Search](#search)", known, label)).toBe(
      "<kbd>&#60;</kbd> <kbd>&#92;</kbd> and [Search](/docs/search/)",
    );
  });

  test("refuses an action that has no key", () => {
    expect(() => forSite("`key:learn`", known, label)).toThrow('"learn" is not an action with a key');
  });
});
