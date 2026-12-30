import { expect, test } from "bun:test";
import { isValidElement, type ReactElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { CodeBlock } from "~/modules/highlight/ui/CodeBlock";
import { packageCardMarkdown } from "~/modules/symbols/packages";
import { SuggestionDiff } from "~/ui/SuggestionDiff";
import { toggleTask } from "../markdown-edit";
import { loadWords, words } from "../safe-html";
import { isGitHubImage, Markdown, markdownNodes } from "./Markdown";

test("without its parser, Markdown shows as written", () => {
  words.renderToHtml = null;
  expect(renderToStaticMarkup(<Markdown source={"**a** < b"} />)).toContain("**a** &lt; b");
});

test("with it, the first draw is formatted", async () => {
  await loadWords();
  expect(renderToStaticMarkup(<Markdown source="**a**" />)).toContain("<strong>a</strong>");
});

test("only images GitHub keeps load on their own", () => {
  expect(isGitHubImage("https://github.com/user-attachments/assets/1234")).toBe(true);
  expect(isGitHubImage("https://avatars.githubusercontent.com/u/1?v=4")).toBe(true);
  expect(isGitHubImage("https://user-images.githubusercontent.com/1/a.png")).toBe(true);
  expect(isGitHubImage("https://github.com/someone/repo/raw/main/a.png")).toBe(false);
  expect(isGitHubImage("https://githubusercontent.com.evil.example/a.png")).toBe(false);
  expect(isGitHubImage("http://avatars.githubusercontent.com/u/1")).toBe(false);
  expect(isGitHubImage("https://tracker.example/pixel.gif")).toBe(false);
  expect(isGitHubImage("pixel.gif")).toBe(false);
});

const html = (source: string, options?: Parameters<typeof markdownNodes>[1]) =>
  renderToStaticMarkup(markdownNodes(source, options));

/** Every element in what Markdown draws, in the order the page shows them. */
function elements(nodes: ReactNode): ReactElement<Record<string, unknown>>[] {
  if (Array.isArray(nodes)) return nodes.flatMap(elements);
  if (!isValidElement<Record<string, unknown>>(nodes)) return [];
  return [nodes, ...elements(nodes.props["children"] as ReactNode)];
}

test("an author's HTML can't run: no script, no handler, no javascript: link, no style or class of theirs", () => {
  const out = html(
    [
      "<script>alert(1)</script>",
      '<img src="https://github.com/user-attachments/assets/1" onerror="alert(1)" style="position:fixed">',
      '<a href="javascript:alert(1)" onclick="alert(1)">one</a> [two](javascript:alert(1)) <a href="JaVaScRiPt:alert(1)">three</a>',
      '<a href="data:text/html,<script>alert(1)</script>">four</a> <a href="&#106;avascript:alert(1)">five</a>',
      '<div class="fixed inset-0" style="position:fixed" id="root">over the page</div>',
      "<iframe src=https://t.example></iframe><svg><a href='javascript:alert(1)'>six</a></svg><style>*{display:none}</style>",
      "<form action=https://t.example><button>seven</button><input name=q></form>",
    ].join("\n\n"),
  );
  expect(out).not.toMatch(/<script|<iframe|<svg|<style|<form|<button|<input/);
  expect(out).not.toMatch(/javascript:|data:text|onerror|onclick|position|inset-0|id="root"/i);
  expect(out).not.toContain("<a ");
  expect(out).toContain(
    '<img src="https://github.com/user-attachments/assets/1" alt="" loading="lazy" decoding="async" referrerPolicy="no-referrer"/>',
  );
  expect(out).toContain("<span>one</span>");
  expect(out).toContain("<div>over the page</div>");
});

test("an image from elsewhere waits behind a button, in Markdown, in HTML and in a <picture>", () => {
  const out = html(
    [
      "![pixel](https://tracker.example/p.gif) ![ours](https://github.com/user-attachments/assets/1)",
      '<img src="https://tracker.example/q.gif" width="16">',
      '<picture><source srcset="https://tracker.example/a.png 1x, https://tracker.example/b.png 2x"><source srcset="https://avatars.githubusercontent.com/u/1 2x"><img src="https://tracker.example/c.png"></picture>',
      '<img src="/relative.png"> <img src="data:image/png;base64,AAAA"> <img srcset="https://tracker.example/d.png 2x">',
    ].join("\n\n"),
  );
  expect(out).toContain("Load image “pixel” from tracker.example</button>");
  expect(out).toContain(
    '<img src="https://github.com/user-attachments/assets/1" alt="ours" loading="lazy" decoding="async" referrerPolicy="no-referrer"/>',
  );
  expect(out).toContain('<source srcSet="https://avatars.githubusercontent.com/u/1 2x"/>');
  expect(out.match(/Load image/g)).toHaveLength(3);
  expect(out).not.toMatch(/(src|srcset)="[^"]*tracker\.example/i);
  expect(out).not.toMatch(/relative\.png|data:image/);
});

test("the nth box drawn ticks the nth task in the source, and an author's own <input> is no box", () => {
  const source = [
    "```\n- [ ] in code\n```",
    "> - [ ] quoted",
    "- [x] tight",
    "",
    "1. [ ] loose",
    "",
    "2. [ ] last",
    "",
    '<input type="checkbox"> <input type="text" value="x">',
  ].join("\n");
  const ticked: number[] = [];
  const boxes = elements(markdownNodes(source, { onToggleTask: (i) => ticked.push(i) })).filter(
    (e) => e.type === "input",
  );
  expect(boxes.map((b) => b.props["checked"])).toEqual([false, true, false, false]);
  for (const box of boxes) (box.props["onChange"] as () => void)();
  expect(ticked).toEqual([0, 1, 2, 3]);
  expect(toggleTask(source, 2)).toContain("1. [x] loose");
  expect(html(source)).toContain(
    '<ul class="contains-task-list"><li class="task-list-item"><input type="checkbox" disabled=""',
  );
});

test("a fence goes to the review's highlighter, a suggestion is drawn as one, and a fence with no language wraps", () => {
  const nodes =
    markdownNodes("```ts\nconst a = 1 < 2;\n```\n\n```suggestion\nlet b;\n```\n\n```\nplain <b>\n```") ?? [];
  const code = elements(nodes).find((e) => e.type === CodeBlock);
  expect(code?.props).toEqual({ source: "const a = 1 < 2;", lang: "ts" });
  // The highlighter needs the page's services: draw the rest without the frame it is in.
  const frame = nodes.find((n) => elements(n).includes(code as ReactElement<Record<string, unknown>>));
  const rest = renderToStaticMarkup(nodes.filter((n) => n !== frame));
  expect(rest).toContain("Suggested change</div>");
  expect(rest).toContain("<code>let b;</code>");
  expect(rest).toContain('<pre class="wrap"><code>plain &lt;b&gt;</code></pre>');
  const diff = elements(markdownNodes("```suggestion\nlet b;\n```", { suggestionBase: ["var b;"] }))[0];
  expect(diff?.type).toBe(SuggestionDiff);
  expect(diff?.props).toEqual({ before: ["var b;"], after: ["let b;"] });
});

test("a ```diff fence is coloured line by line, and a ```text fence keeps its columns", () => {
  const diff = html("```diff\n@@ -1 +1 @@\n-old\n+new\n same\n```");
  const line = (kind: string, sign: string, text: string) =>
    `<span class="line" data-kind="${kind}"><span class="sign">${sign}</span><span class="text">${text}</span></span>`;
  expect(diff).toContain(line("hunk", "", "@@ -1 +1 @@"));
  expect(diff).toContain(line("del", "-", "old"));
  expect(diff).toContain(line("add", "+", "new"));
  expect(diff).toContain(line("context", "", "same"));
  expect(html("```diff\n+++ b/total.ts\n```")).toContain(line("context", "", "+++ b/total.ts"));
  expect(html("```text\na  ->  b\n```")).toBe(
    '<div class="code-frame"><pre class="plain"><code>a  -&gt;  b</code></pre></div>',
  );
});

test("GitHub's Markdown: tables, autolinks, strikethrough, footnotes, alerts and its HTML", () => {
  const out = html(
    [
      "| a | b |\n|:-:|--:|\n| 1 | 2 |",
      "~~gone~~ www.example.com https://a.example/b me@a.example",
      "Note[^1].\n\n[^1]: The note.",
      "> [!WARNING]\n> Careful **now**.",
      "> [!NOTE] not an alert",
      "<details open><summary>More &rarr;</summary>\n\ninner *text*\n\n</details>",
      '5. five\n6. six\n\n<kbd>⌘K</kbd> H<sub>2</sub>O<br>next <div align="center">mid</div>',
    ].join("\n\n"),
    { id: "c1-" },
  );
  expect(out).toContain('<th style="text-align:center">a</th><th style="text-align:right">b</th>');
  expect(out).toContain("<del>gone</del>");
  expect(out).toContain(
    '<a href="http://www.example.com" target="_blank" rel="noreferrer noopener">www.example.com</a>',
  );
  expect(out).toContain('<a href="https://a.example/b" target="_blank"');
  expect(out).toContain('<a href="mailto:me@a.example" target="_blank"');
  expect(out).toContain('<sup class="footnote-ref"><a href="#c1-fn-1" id="c1-fnref-1">1</a></sup>');
  expect(out).toContain('<li id="c1-fn-1">');
  expect(out).toContain('<a href="#c1-fnref-1" class="footnote-backref" aria-label="Back to reference 1">↩</a>');
  expect(out).toContain(
    '<blockquote class="alert alert-warning"><p class="alert-title">Warning</p><p>Careful <strong>now</strong>.</p>',
  );
  expect(out).toContain("<p>[!NOTE] not an alert</p>");
  expect(out).toContain('<details open=""><summary>More →</summary>');
  expect(out).toContain("<p>inner <em>text</em></p>");
  expect(out).toContain('<ol start="5"><li>five</li><li>six</li></ol>');
  expect(out).toContain('<kbd>⌘K</kbd> H<sub>2</sub>O<br/>next </p><div style="text-align:center">mid</div>');
});

test("an answer still arriving draws its unfinished bold, code and fence as if closed", () => {
  expect(html("So **bold `co", { streaming: true })).toBe("<p>So <strong>bold <code>co</code></strong></p>");
  expect(html("See [the docs](https://a.exam", { streaming: true })).toBe("<p>See <span>the docs</span></p>");
  expect(html("```\nlet a", { streaming: true })).toBe(
    '<div class="code-frame"><pre class="wrap"><code>let a</code></pre></div>',
  );
  expect(html("So **bold `co")).toBe("<p>So **bold `co</p>");
});

test("a package card's words from the registry stay words: no link, no image, no HTML of theirs", () => {
  const card = packageCardMarkdown(
    { eco: "npm", name: "left-pad", col: 0, end: 8 },
    {
      eco: "npm",
      name: "left-pad",
      latest: "1.3.0",
      license: "MIT](https://t.example)",
      deprecated: "use [this](https://t.example) <img src=https://t.example/p.gif>",
      description: "see https://t.example, WWW.t.example or me@t.example ![x](https://t.example/p.png) <b>bold</b>",
      links: [{ label: "Home](https://t.example) [x", url: "https://a.example/x (y)" }],
    },
  );
  const out = html(card);
  expect(out.match(/<a /g)).toHaveLength(1);
  expect(out).toContain('<a href="https://a.example/x%20%28y%29" target="_blank" rel="noreferrer noopener">');
  expect(out).not.toMatch(/<img|<button|<b>/);
  expect(out).toContain("&lt;b&gt;bold&lt;/b&gt;");
});
