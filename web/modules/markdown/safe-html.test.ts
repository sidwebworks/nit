import { beforeAll, expect, test } from "bun:test";
import { loadWords, namedCacheSize, safeHref, safeHtml, textOf } from "./safe-html";

beforeAll(loadWords);

test("only web addresses, mail, phone and a place on the page are links", () => {
  for (const ok of ["https://a.example/x?y#z", "http://a.example", "mailto:me@a.example", "tel:+1", "#fn-1"])
    expect(safeHref(ok)).toBe(ok);
  for (const bad of [
    "javascript:alert(1)",
    " javascript:alert(1)",
    "JAVASCRIPT:alert(1)",
    "java\tscript:alert(1)",
    "data:text/html,x",
    "vbscript:x",
    "file:///etc/passwd",
    "//t.example/x",
    "/api/secret",
    "docs/x.md",
    '#"><x',
  ])
    expect(safeHref(bad)).toBeNull();
});

test("unknown elements lose their tags, dangerous ones their content, and every attribute not known is dropped", () => {
  expect(safeHtml('<p onclick="x()" class="fixed" style="x" title="t">a<font color=red>b</font></p>')).toEqual([
    { tag: "p", attrs: { title: "t" }, children: ["ab"] },
  ]);
  expect(safeHtml("a<style>p{}</style><svg><p>in</p></svg><template><b>t</b></template>b")).toEqual(["ab"]);
  expect(safeHtml('<code class="language-ts evil">x</code><a id="top" href="#fn-1" id="fnref-1">1</a>')).toEqual([
    { tag: "code", attrs: { class: "language-ts" }, children: ["x"] },
    { tag: "a", attrs: { href: "#fn-1" }, children: ["1"] },
  ]);
});

test("HTML as people write it: unclosed items and cells, comments, stray brackets, references", () => {
  expect(safeHtml("<ul>\n<li>a\n<li>b</ul>")).toEqual([
    {
      tag: "ul",
      attrs: {},
      children: [
        { tag: "li", attrs: {}, children: ["a\n"] },
        { tag: "li", attrs: {}, children: ["b"] },
      ],
    },
  ]);
  expect(safeHtml("<table><tr><td>1<td>2<tr><td>3</table>").map(textOf).join("")).toBe("123");
  expect(safeHtml("<table><tr><td>1<td>2<tr><td>3</table>")).toMatchObject([
    { children: [{ children: [{ tag: "td" }, { tag: "td" }] }, { children: [{ tag: "td" }] }] },
  ]);
  expect(safeHtml("a <!-- <b>hidden</b> --> b < c &amp; &lt;d&gt; &copy; &#x41;&#66; &nope; </b>e")).toEqual([
    "a  b < c & <d> © AB &nope; e",
  ]);
  expect(safeHtml("<p>one<div>two</div>")).toMatchObject([{ tag: "p" }, { tag: "div" }]);
});

test("unknown named references are not kept: a comment's own names don't grow the table", () => {
  const before = namedCacheSize();
  const names = Array.from({ length: 2000 }, (_, i) => `nope${i}`);
  const source = names.map((name) => `&${name};`).join(" ");
  expect(safeHtml(source).map(textOf).join("")).toBe(source);
  expect(namedCacheSize()).toBe(before);
});

test("a comment built to make reading it slow or deep is still read at once", () => {
  const started = performance.now();
  safeHtml(`${"<a ".repeat(20000)}"${"x".repeat(20000)}`);
  const deep = safeHtml(`${"<div>".repeat(5000)}x`);
  let depth = 0;
  for (let n = deep[0]; typeof n === "object"; n = n.children[0]) depth++;
  expect(depth).toBeLessThan(100);
  expect(performance.now() - started).toBeLessThan(1000);
});
