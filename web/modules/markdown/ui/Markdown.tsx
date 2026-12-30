import { type CSSProperties, createElement, type ReactNode, useId, useMemo, useState } from "react";
import { CodeBlock } from "~/modules/highlight/ui/CodeBlock";
import { basename } from "~/shared/lib/words";
import { Button } from "~/ui/Button";
import { SuggestionDiff } from "~/ui/SuggestionDiff";
import { type SafeElement, type SafeNode, safeHtml, textOf, wordsHtml } from "../safe-html";
import { CodeFrame, DiffLines } from "./CodeFrame";

/** An image GitHub keeps (an upload, an avatar, a bot's icon): loading it tells no one else you read this. */
export function isGitHubImage(src: string) {
  try {
    const url = new URL(src);
    return (
      url.protocol === "https:" &&
      (url.hostname.endsWith(".githubusercontent.com") ||
        (url.hostname === "github.com" && url.pathname.startsWith("/user-attachments/")))
    );
  } catch {
    return false;
  }
}

/**
 * Inline, as GitHub draws them (bots put 16px icons in headings and summaries). An image from
 * anywhere else is a request to its author's server, which can count who read the text: it loads
 * when you ask.
 */
function Image({
  src,
  alt,
  width,
  height,
}: {
  src?: string | undefined;
  alt?: string | undefined;
  width?: string | undefined;
  height?: string | undefined;
}) {
  const [asked, setAsked] = useState(false);
  if (!src) return null;
  if (asked || isGitHubImage(src))
    return (
      <img
        src={src}
        alt={alt ?? ""}
        width={width}
        height={height}
        loading="lazy"
        decoding="async"
        referrerPolicy="no-referrer"
      />
    );
  return (
    <Button
      size="sm"
      title={src}
      onClick={(e) => {
        // Inside a link, the click loads the image instead of following it.
        e.preventDefault();
        e.stopPropagation();
        setAsked(true);
      }}
    >
      Load image{alt ? ` “${alt}”` : ""} from {new URL(src).host}
    </Button>
  );
}

function SuggestionBlock({ source }: { source: string }) {
  return (
    <div className="overflow-hidden rounded-control ring ring-line">
      <div className="bg-inset px-2.5 py-1 font-sans text-caption font-medium text-ink-3">Suggested change</div>
      <pre className="!rounded-none !shadow-none bg-green-tint">
        <code>{source}</code>
      </pre>
    </div>
  );
}

const isElement = (node: SafeNode | undefined, tag: string): node is SafeElement =>
  typeof node === "object" && node.tag === tag;

/** The first thing in an element that isn't the line break its HTML was laid out with. */
const firstOf = (el: SafeElement) => el.children.find((c) => typeof c !== "string" || c.trim() !== "");

/** The box of a task-list item: the first thing in it, or in its first paragraph when the list is loose. */
function taskBox(li: SafeElement) {
  const p = firstOf(li);
  const first = isElement(p, "p") ? firstOf(p) : p;
  return isElement(first, "input") && first.attrs["type"] === "checkbox" ? first : null;
}

const ALERTS = { NOTE: "Note", TIP: "Tip", IMPORTANT: "Important", WARNING: "Warning", CAUTION: "Caution" };
const ALERT = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][^\S\n]*(?:\n|$)/;

/** A quote that opens with [!NOTE] (or TIP, IMPORTANT, WARNING, CAUTION) is GitHub's alert of that name. */
function alertOf(quote: SafeElement) {
  const first = firstOf(quote);
  if (!isElement(first, "p")) return null;
  const [text, ...inline] = first.children;
  const marker = typeof text === "string" ? ALERT.exec(text) : null;
  if (!marker || typeof text !== "string") return null;
  const said = [text.slice(marker[0].length), ...inline];
  const body = said.some((n) => typeof n !== "string" || n.trim()) ? [{ ...first, children: said }] : [];
  const after = quote.children.slice(quote.children.indexOf(first) + 1);
  return { name: marker[1] as keyof typeof ALERTS, children: [...body, ...after] };
}

/** The attributes safe-html keeps that React sets under the same or another name; the rest are set by hand below. */
const PROPS: Record<string, string> = {
  title: "title",
  dir: "dir",
  class: "className",
  colspan: "colSpan",
  rowspan: "rowSpan",
  datetime: "dateTime",
  "aria-label": "aria-label",
};

type Drawing = {
  id: string;
  /** Task boxes drawn so far: a box's place in that count is the task it ticks. */
  tasks: number;
  boxes: Set<SafeElement>;
  onToggleTask?: ((index: number) => void) | undefined;
  suggestionBase: string[] | null;
  /** Given, a place named in code (`src/pay.ts:13`) is a link that goes there. */
  onPlace?: ((path: string, line: number) => void) | undefined;
  /** Code blocks are the text's own lines, without a header to name or copy them: a hover's signature. */
  isCodeInline: boolean;
};

const DIFF = new Set(["diff", "patch"]);
const PLAIN = new Set(["text", "txt", "plain", "plaintext", "ascii"]);

/** A file and a line, as a finding names a place: `src/pay.ts:13`, `src/pay.ts:13-20`. */
const PLACE = /^((?:[\w@.+-]+\/)*[\w@.+-]+\.[A-Za-z0-9]+):(\d+)(?:-\d+)?$/;

function draw(nodes: SafeNode[], d: Drawing): ReactNode[] {
  return nodes.map((node, i) => (typeof node === "string" ? node : drawElement(node, i, d)));
}

function drawElement(node: SafeElement, key: number, d: Drawing): ReactNode {
  const { tag, attrs } = node;
  switch (tag) {
    case "img":
      // Keyed by its address: a new image in this place asks again.
      return (
        <Image
          key={`${key}:${attrs["src"]}`}
          src={attrs["src"]}
          alt={attrs["alt"]}
          width={attrs["width"]}
          height={attrs["height"]}
        />
      );
    case "source": {
      // A <picture>'s other sources load only from GitHub; otherwise its <img> stands, asked for.
      const srcset = attrs["srcset"];
      return srcset?.split(",").every((c) => isGitHubImage(c.trim().split(/\s+/)[0] ?? "")) ? (
        <source key={key} srcSet={srcset} media={attrs["media"]} type={attrs["type"]} />
      ) : null;
    }
    case "a": {
      const { href } = attrs;
      const children = draw(node.children, d);
      // An address safe-html turned down: its words stay, as words.
      if (!href) return <span key={key}>{children}</span>;
      if (!href.startsWith("#"))
        return (
          <a key={key} href={href} target="_blank" rel="noreferrer noopener">
            {children}
          </a>
        );
      // A footnote and its way back: on this page, without touching the address.
      const to = d.id + href.slice(1);
      return (
        <a
          key={key}
          href={`#${to}`}
          id={attrs["id"] && d.id + attrs["id"]}
          className={attrs["class"]}
          aria-label={attrs["aria-label"]}
          onClick={(e) => {
            e.preventDefault();
            document.getElementById(to)?.scrollIntoView({ block: "nearest" });
          }}
        >
          {children}
        </a>
      );
    }
    case "code": {
      // Inline code that names a place is a short link to it: the file's name and the line.
      const place = d.onPlace ? PLACE.exec(textOf(node)) : null;
      if (!place || !d.onPlace) break;
      const { onPlace } = d;
      const path = place[1] ?? "";
      const line = place[2] ?? "";
      return (
        <button
          key={key}
          type="button"
          title={`${path}:${line}`}
          onClick={(e) => {
            e.stopPropagation();
            onPlace(path, Number(line));
          }}
          className="rounded-chip bg-hover px-1 font-mono text-caption text-accent-ink hover:underline"
        >
          {basename(path)}:{line}
        </button>
      );
    }
    case "pre": {
      // Fenced blocks are the <code> inside a <pre>; any other <code> is inline.
      const code = node.children.find((c) => isElement(c, "code"));
      if (!isElement(code, "code")) break;
      const lang = /language-([\w+#.-]+)/.exec(code.attrs["class"] ?? "")?.[1];
      const source = textOf(code).replace(/\n$/, "");
      if (lang === "suggestion")
        return d.suggestionBase?.length ? (
          <SuggestionDiff key={key} before={d.suggestionBase} after={source === "" ? [] : source.split("\n")} />
        ) : (
          <SuggestionBlock key={key} source={source} />
        );
      // As on GitHub, a fence without a language is plain text; it's usually prose (bot
      // prompts, logs), so it wraps instead of scrolling sideways.
      if (!lang)
        return (
          <CodeFrame key={key}>
            <pre className="wrap">
              <code>{source}</code>
            </pre>
          </CodeFrame>
        );
      if (DIFF.has(lang))
        return (
          <CodeFrame key={key}>
            <DiffLines source={source} />
          </CodeFrame>
        );
      // Named as plain text, it's drawn as written: a diagram keeps its columns.
      if (PLAIN.has(lang))
        return (
          <CodeFrame key={key}>
            <pre className="plain">
              <code>{source}</code>
            </pre>
          </CodeFrame>
        );
      return (
        <CodeFrame key={key} lang={lang} source={d.isCodeInline ? undefined : source}>
          <CodeBlock source={source} lang={lang} />
        </CodeFrame>
      );
    }
    case "input": {
      // Only a task's box is drawn (its <li> names it): an author's own <input> is not.
      if (!d.boxes.has(node)) return null;
      const index = d.tasks++;
      const { onToggleTask } = d;
      return (
        <input
          key={key}
          type="checkbox"
          checked={"checked" in attrs}
          disabled={!onToggleTask}
          onChange={() => onToggleTask?.(index)}
          onClick={(e) => e.stopPropagation()}
          aria-label="Task"
        />
      );
    }
    case "blockquote": {
      const alert = alertOf(node);
      if (!alert) break;
      return (
        <blockquote key={key} className={`alert alert-${alert.name.toLowerCase()}`}>
          <p className="alert-title">{ALERTS[alert.name]}</p>
          {draw(alert.children, d)}
        </blockquote>
      );
    }
  }

  const props: Record<string, unknown> = { key };
  for (const [name, value] of Object.entries(attrs)) if (PROPS[name]) props[PROPS[name]] = value;
  const id = attrs["id"];
  if (id) props["id"] = d.id + id;
  if (tag === "ol" && Number(attrs["start"]) >= 0) props["start"] = Number(attrs["start"]);
  if (tag === "details" && "open" in attrs) props["open"] = true;
  const align = attrs["align"];
  if (align && /^(left|center|right)$/i.test(align))
    props["style"] = { textAlign: align.toLowerCase() } as CSSProperties;

  // GitHub's classes for a task list, which the .md styles expect.
  if (tag === "ul" && node.children.some((c) => isElement(c, "li") && taskBox(c)))
    props["className"] = "contains-task-list";
  const box = tag === "li" ? taskBox(node) : null;
  if (box) {
    d.boxes.add(box);
    props["className"] = "task-list-item";
  }
  return node.children.length ? createElement(tag, props, draw(node.children, d)) : createElement(tag, props);
}

/**
 * GitHub-flavoured Markdown through Pierre's Words: tables, task lists, strikethrough, autolinks,
 * footnotes, and the HTML GitHub allows (safe-html.ts cuts an author's HTML down to it, and to web
 * addresses). While an answer streams, an unfinished **bold**, `code` or link renders as if it
 * were closed instead of flashing raw syntax.
 *
 * nit draws the pieces itself: code with Pierre's highlighter (one engine per page), suggestion
 * blocks, alerts, links in a new tab, images from elsewhere only when asked, and task boxes that
 * can be ticked.
 */
export function Markdown({
  source,
  onToggleTask,
  streaming = false,
  suggestionBase = null,
  onPlace,
  isCodeInline = false,
}: {
  source: string;
  /** Code blocks without their header (language, Copy): where the code is the text itself, as in a hover. */
  isCodeInline?: boolean;
  onToggleTask?: (index: number) => void;
  /** Given, a place named in code is a link that goes there (see `Drawing`). */
  onPlace?: (path: string, line: number) => void;
  /** The lines a ```suggestion block replaces: with them it's drawn as a diff, as on GitHub. */
  suggestionBase?: string[] | null;
  /** The text is still arriving (an answer from Claude). */
  streaming?: boolean;
}) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const nodes = useMemo(
    () =>
      markdownNodes(source, {
        id: `${id}-`,
        streaming,
        onToggleTask,
        suggestionBase,
        onPlace,
        isCodeInline,
      }),
    [source, id, streaming, onToggleTask, suggestionBase, onPlace, isCodeInline],
  );
  return nodes ? <div className="md">{nodes}</div> : <p className="md whitespace-pre-wrap">{source}</p>;
}

/**
 * What Markdown draws inside its box, or null without the parser. `id` goes before the footnotes'
 * ids, so two comments on one page don't share them.
 */
export function markdownNodes(
  source: string,
  {
    id = "",
    streaming = false,
    onToggleTask,
    suggestionBase = null,
    onPlace,
    isCodeInline = false,
  }: {
    id?: string;
    isCodeInline?: boolean;
    streaming?: boolean;
    onToggleTask?: ((index: number) => void) | undefined;
    suggestionBase?: string[] | null;
    onPlace?: ((path: string, line: number) => void) | undefined;
  } = {},
) {
  const html = wordsHtml(source, streaming);
  if (html === null) return null;
  return draw(safeHtml(html), { id, tasks: 0, boxes: new Set(), onToggleTask, suggestionBase, onPlace, isCodeInline });
}
