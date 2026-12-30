// Relative, not ~/: Bun reads paths from the nearest tsconfig.json, which here is the site's.
import ACTION_KEYS from "../web/modules/commands/actions.json" with { type: "json" };

/**
 * nit's docs: Markdown pages in docs/pages/, published as a website by
 * scripts/docs.ts (toc.ts has its address).
 *
 * A page is `# Title`, then a paragraph that says what it is for, then the rest. In the rest,
 * `## ` starts a section, `[words](#page)` links to another page, and inline code names a key:
 * `key:<action id>` is that action's default key, `kbd:Mod+k` a key as written.
 */
export type DocPage = {
  id: string;
  group: string;
  title: string;
  /** The paragraph under the title: what the page is for. */
  summary: string;
  /** Its `## ` headings, in order. */
  sections: { id: string; title: string }[];
  /** The Markdown after the summary. */
  body: string;
};

/** A heading's id: its words in lowercase, joined by dashes. */
export function slug(text: string) {
  return text
    .toLowerCase()
    .replace(/[`*_]/g, "")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

/** A page from its Markdown. Throws when it has no title or no summary, which its test catches first. */
export function parsePage(id: string, group: string, source: string): DocPage {
  const match = /^# (.+)\n+([\s\S]*)$/.exec(source.trim());
  const title = match?.[1];
  const rest = match?.[2];
  if (title === undefined || rest === undefined)
    throw new Error(`The docs page "${id}" doesn't start with a "# " title`);
  const [summary = "", ...after] = rest.split(/\n[^\S\n]*\n/);
  if (!summary.trim() || /^[#>|`\-*\d]/.test(summary.trim()))
    throw new Error(`The docs page "${id}" needs a paragraph under its title that says what it is for`);
  const body = after.join("\n\n").trim();
  return {
    id,
    group,
    title: title.trim(),
    summary: summary.replace(/\s*\n\s*/g, " ").trim(),
    sections: [...body.matchAll(/^## (.+)$/gm)].flatMap((m) => {
      const section = m[1];
      return section === undefined ? [] : [{ id: slug(section), title: section.trim() }];
    }),
    body,
  };
}

/** The actions that have a key, and the first key each has (actions.json, which the list's test writes). */
export const defaultKeys = (): Map<string, string> =>
  new Map(Object.entries(ACTION_KEYS).flatMap(([id, [key]]) => (key ? [[id, key]] : [])));

/**
 * A page's Markdown as the site shows it: each `key:` and `kbd:` becomes the key, drawn by
 * `label` ("⇧⌘F", a sequence "g then d", like ui/Kbd), and a link to another page becomes that
 * page's address.
 * Throws on an action with no key, which the pages' test catches first.
 */
export function forSite(markdown: string, keys: Map<string, string>, label: (key: string) => string) {
  const kbd = (key: string) =>
    label(key)
      .split(" ")
      // A backslash too: Markdown reads one before "<" as an escape.
      .map((step) => `<kbd>${step.replace(/[&<>\\|]/g, (c) => `&#${c.charCodeAt(0)};`)}</kbd>`)
      .join(' <span class="then">then</span> ');
  return markdown
    .replace(/`(key|kbd):([^`]+)`/g, (_, kind: string, name: string) => {
      const key = kind === "kbd" ? name : keys.get(name);
      if (key === undefined) throw new Error(`"${name}" is not an action with a key`);
      return kbd(key);
    })
    .replace(/\]\(#([\w-]+)\)/g, "](/docs/$1/)");
}
