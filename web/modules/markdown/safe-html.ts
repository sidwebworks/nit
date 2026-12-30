/**
 * The HTML Words writes for a comment, read into a tree of only what nit draws. Words keeps the
 * raw HTML a comment carries (GitHub comments are full of <details>, <img width> and <kbd>), so
 * this is where an author's HTML is cut down to GitHub's safe set: known elements, known
 * attributes, web addresses only. The page builds React elements from the tree and never hands
 * the string to the browser, so there is one reading of it (this one) and nothing here can run.
 */
export type SafeElement = { tag: string; attrs: Record<string, string>; children: SafeNode[] };
export type SafeNode = string | SafeElement;

/** What GitHub's sanitizer keeps, with the footnotes' <section> and a task's <input>. */
const ELEMENTS = new Set(
  (
    "h1 h2 h3 h4 h5 h6 p br hr pre code blockquote ul ol li dl dt dd table thead tbody tfoot tr th td caption " +
    "a img picture source b i strong em del ins s strike sub sup kbd samp var tt q cite dfn abbr mark small " +
    "span div details summary figure figcaption ruby rt rp time wbr bdo section input"
  ).split(" "),
);
const VOID = new Set("br hr img source wbr input area base col embed link meta param track".split(" "));
/** Dropped with all they hold; any other unknown element only loses its tags. */
const DROPPED = new Set(
  "script style title textarea select option iframe object noscript template svg math head".split(" "),
);
const ANY = "title dir align".split(" ");
const ATTRIBUTES: Record<string, string[]> = {
  a: ["href", "id", "class", "aria-label"],
  img: ["src", "alt", "width", "height"],
  source: ["srcset", "media", "type"],
  input: ["type", "checked"],
  ol: ["start"],
  li: ["id"],
  td: ["colspan", "rowspan"],
  th: ["colspan", "rowspan"],
  details: ["open"],
  time: ["datetime"],
  code: ["class"],
  sup: ["class"],
  section: ["class"],
};
/** The only classes and ids kept are the ones Words writes: a fence's language and the footnotes'. */
const CLASS = /^(language-[\w+#.-]+|footnotes|footnote-ref|footnote-backref)$/;
const ID = /^fn(ref)?-[\w-]+$/;

/** A web address, an email or a place on this page; anything else (javascript:, data:, a path) is no link. */
export function safeHref(url: string) {
  if (/^#[\w-]*$/.test(url)) return url;
  try {
    return ["http:", "https:", "mailto:", "tel:"].includes(new URL(url).protocol) ? url : null;
  } catch {
    return null;
  }
}
const safeSrc = (url: string) => (/^https?:\/\//i.test(url) && URL.canParse(url) ? url : null);

function attribute(tag: string, name: string, value: string): string | null {
  if (!ANY.includes(name) && !ATTRIBUTES[tag]?.includes(name)) return null;
  if (name === "href") return safeHref(value);
  if (name === "src") return safeSrc(value);
  if (name === "srcset")
    return value.split(",").every((candidate) => safeSrc(candidate.trim().split(/\s+/)[0] ?? "")) ? value : null;
  if (name === "class")
    return (
      value
        .split(/\s+/)
        .filter((c) => CLASS.test(c))
        .join(" ") || null
    );
  if (name === "id") return ID.test(value) ? value : null;
  return value;
}

const NAMED = new Map([
  ["amp", "&"],
  ["lt", "<"],
  ["gt", ">"],
  ["quot", '"'],
  ["apos", "'"],
  ["nbsp", "\u00a0"],
]);
/** A cap on what the table may keep, should Words ever name more references. */
const NAMED_LIMIT = 4096;
/** Words holds the whole table of named references: one it knows comes back as the character. */
function named(name: string) {
  const known = NAMED.get(name);
  if (known !== undefined) return known;
  const out = /^<p>(.*)<\/p>\s*$/s.exec(wordsHtml(`&${name};`) ?? "")?.[1];
  if (!out || out.startsWith("&")) return `&${name};`;
  if (NAMED.size < NAMED_LIMIT) NAMED.set(name, out);
  return out;
}
/** How many named references are kept; exported for the test that unknown names don't grow it. */
export const namedCacheSize = () => NAMED.size;
const decode = (text: string) =>
  text.replace(/&(?:#(\d+)|#x([\da-f]+)|(\w+));/gi, (_, dec?: string, hex?: string, name?: string) => {
    if (name) return named(name);
    const code = dec ? Number(dec) : Number.parseInt(hex ?? "", 16);
    return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "\ufffd";
  });

// A tag longer than this is text: an unclosed quote can't make every "<" after it scan to the end.
const TAG =
  /<(\/?)([a-zA-Z][^\s/>]{0,40})((?:[^>"']|"[^"]{0,4096}"|'[^']{0,4096}'){0,1024})>|<!--[\s\S]*?(?:-->|$)|<[!?][^>]*>/y;
const ATTRIBUTE = /([^\s"'<>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
/** A start tag ends these when they are still open, as a browser's parser does. */
const ENDS: Record<string, string[]> = {
  li: ["li"],
  dt: ["dt", "dd"],
  dd: ["dt", "dd"],
  tr: ["tr"],
  td: ["td", "th"],
  th: ["td", "th"],
};
const BLOCKS = new Set("p div ul ol dl table blockquote pre details hr h1 h2 h3 h4 h5 h6 section figure".split(" "));
/** Between these and their children a line break is only how the HTML was laid out. */
const NO_TEXT = new Set("ul ol table thead tbody tfoot tr dl picture".split(" "));
/** Deeper than any real comment; past it tags stop nesting, so nothing recurses without end. */
const MAX_DEPTH = 64;

type Frame = { tag: string; children: SafeNode[]; dropped: boolean };

export function safeHtml(html: string): SafeNode[] {
  const root: SafeNode[] = [];
  const rootFrame: Frame = { tag: "", children: root, dropped: false };
  const stack: Frame[] = [rootFrame];
  const top = (): Frame => stack[stack.length - 1] ?? rootFrame;
  const text = (raw: string) => {
    const frame = top();
    if (frame.dropped || raw === "") return;
    // The same between the blocks Words writes, one to a line.
    if ((NO_TEXT.has(frame.tag) || stack.length === 1) && !raw.trim()) return;
    const value = decode(raw);
    const last = frame.children[frame.children.length - 1];
    if (typeof last === "string") frame.children[frame.children.length - 1] = last + value;
    else frame.children.push(value);
  };
  const close = (tags: string[], within?: Set<string>) => {
    for (let i = stack.length - 1; i > 0; i--) {
      const frame = stack[i];
      if (!frame) return;
      if (tags.includes(frame.tag)) {
        stack.length = i;
        return;
      }
      if (within?.has(frame.tag)) return;
    }
  };

  let at = 0;
  while (at < html.length) {
    const open = html.indexOf("<", at);
    if (open === -1) {
      text(html.slice(at));
      break;
    }
    text(html.slice(at, open));
    TAG.lastIndex = open;
    const m = TAG.exec(html);
    if (!m) {
      text("<");
      at = open + 1;
      continue;
    }
    at = TAG.lastIndex;
    if (!m[2]) continue; // a comment or a declaration
    const tag = m[2].toLowerCase();
    if (m[1]) {
      close([tag]);
      continue;
    }
    if (ENDS[tag]) close(ENDS[tag], new Set(["ul", "ol", "dl", "table"]));
    if (BLOCKS.has(tag) && top().tag === "p") stack.pop();
    const parent = top();
    const kept = ELEMENTS.has(tag) && !parent.dropped && stack.length < MAX_DEPTH;
    let children = parent.children;
    if (kept) {
      const attrs: Record<string, string> = {};
      // As in a browser, the first of two attributes with one name is the one that counts.
      const seen = new Set<string>();
      for (const a of (m[3] ?? "").matchAll(ATTRIBUTE)) {
        const rawName = a[1];
        if (!rawName) continue;
        const name = rawName.toLowerCase();
        if (seen.has(name)) continue;
        seen.add(name);
        const value = attribute(tag, name, decode(a[2] ?? a[3] ?? a[4] ?? ""));
        if (value !== null) attrs[name] = value;
      }
      const element: SafeElement = { tag, attrs, children: [] };
      parent.children.push(element);
      children = element.children;
    }
    if (!VOID.has(tag)) stack.push({ tag, children, dropped: parent.dropped || DROPPED.has(tag) });
  }
  return root;
}

export const textOf = (node: SafeNode): string =>
  typeof node === "string" ? node : node.children.map(textOf).join("");

type RenderToHtml = typeof import("@pierre/words/no-math").renderToHtml;

/** The parser, once it is loaded. Exported for the test of a page without it. */
export const words: { renderToHtml: RenderToHtml | null } = { renderToHtml: null };

/**
 * Loads Words, the Markdown parser. Every page waits for it with its own code (router.tsx), so text
 * is never drawn as written and then again formatted. It's WebAssembly: a browser that refuses it
 * (Safari in Lockdown Mode) still gets the page, with Markdown as written.
 */
export const loadWords = () =>
  import("@pierre/words/no-math").then(
    (m) => {
      words.renderToHtml = m.renderToHtml;
    },
    (e: unknown) => console.warn("nit: Markdown shows as written, its parser didn't load", e),
  );

/** `source` as HTML, or null without the parser. */
export function wordsHtml(source: string, incomplete = false) {
  // Words answers with bytes in its own memory, which the next render writes over: read them now.
  return words.renderToHtml && new TextDecoder().decode(words.renderToHtml(source, { incomplete }));
}
