import { type FileDiffMetadata, parsePatchFiles } from "@pierre/diffs";
import { type KeyboardEvent, type ReactNode, use, useRef, useState } from "react";
import { PlainDiff } from "~/modules/diff/ui/pool";
import { roundFrom } from "~/shared/lib/words";
import { Check, Sparks } from "~/ui/icons";
import { Kbd } from "~/ui/Tooltip";
import { Find } from "./controls/layout";

const BEFORE = `@@ -1,5 +1,5 @@
 export function sum(items, round) {
   let t = 0;
   for (const i of items) t += i.price;
-  return t;
+  return round ? Math.round(t) : t;
 }`;
/** What applying the comment leaves. */
const AFTER = `@@ -1,5 +1,6 @@
 export function sum(items, round) {
   let t = 0;
   for (const i of items) t += i.price;
-  return round ? Math.round(t) : t;
+  const r = Math.round(Math.abs(t));
+  return round ? Math.sign(t) * r : t;
 }`;

const parsed = new Map<string, FileDiffMetadata>();
function diffOf(hunk: string) {
  const known = parsed.get(hunk);
  if (known) return known;
  const patch = `diff --git a/sum.ts b/sum.ts\n--- a/sum.ts\n+++ b/sum.ts\n${hunk}\n`;
  const file = parsePatchFiles(patch, { cacheKeyPrefix: `pro-${parsed.size}` })[0]?.files[0];
  if (!file) throw new Error("Couldn't parse the tour diff.");
  parsed.set(hunk, file);
  return file;
}

/** What is said about the changed line, hung from it as a comment is in a review. */
const Said = ({ children }: { children: ReactNode }) => (
  <div className="ml-10 flex flex-col gap-2 border-l border-accent py-2 pl-3.5">{children}</div>
);

const ORDER = [
  ["sum.ts", "The change itself"],
  ["total.ts", "Its only caller, passing cents"],
  ["sum.test.ts", "What it promises now"],
];

/** `action`: the action that starts it, by id; its key shows by the name. */
type Feature = { name: string; action?: string; text: string; scene: ReactNode };

const FEATURES: Feature[] = [
  {
    name: "Co-review",
    text: "Reads the whole diff and proposes comments. Nothing is posted until you accept it.",
    scene: (
      <>
        <PlainDiff diff={diffOf(BEFORE)} />
        <Said>
          <p className="flex items-center gap-2 text-body text-ink">
            <Sparks width={14} height={14} className="shrink-0 text-accent-ink" />A negative total rounds toward zero
            here.
          </p>
          <p className="flex items-center gap-4 text-caption text-ink-2">
            <span className="flex items-center gap-1.5">
              Accept <Kbd action="accept-proposal" quiet />
            </span>
            <span className="flex items-center gap-1.5">
              Dismiss <Kbd action="delete-comment" quiet />
            </span>
          </p>
        </Said>
      </>
    ),
  },
  {
    name: "Ask about any lines",
    action: "ask",
    text: "The answer comes in under the lines you chose, read from the code around them.",
    scene: (
      <>
        <PlainDiff diff={diffOf(BEFORE)} />
        <Said>
          <p className="text-body text-ink-3">What could go wrong here?</p>
          <p className="text-body text-pretty text-ink">
            total.ts passes cents, so rounding changes nothing there. A refund, below zero, rounds the other way.
          </p>
        </Said>
      </>
    ),
  },
  {
    name: "Reading order",
    text: "The files in the order that makes the change easiest to follow, each with why it comes next.",
    scene: (
      <ol className="flex flex-col py-2">
        {ORDER.map(([file, why], n) => (
          <li key={file} className="flex gap-2.5 border-line-soft py-2 not-first:border-t">
            <span className="w-4 shrink-0 text-right font-mono text-caption text-ink-3 tabular-nums">{n + 1}</span>
            <span className="flex min-w-0 flex-col">
              <span className="font-mono text-caption text-ink">{file}</span>
              <span className="text-body text-ink-2">{why}</span>
            </span>
          </li>
        ))}
      </ol>
    ),
  },
  {
    name: "Apply with AI",
    action: "agent-apply",
    text: "Hand your comments to AI, then review what it changed.",
    scene: (
      <>
        <p className="flex h-8 items-center gap-2 pl-3 text-body text-ink-3">
          <Check width={14} height={14} weight="bold" className="shrink-0 text-green" />A negative total rounds toward
          zero here.
        </p>
        <PlainDiff diff={diffOf(AFTER)} />
      </>
    ),
  },
];

/**
 * What nit Pro adds, shown on one small change: the features at the left, and what the one you
 * are on does to that change at the right. Not drawn while searching Settings.
 */
export function ProTour() {
  const [at, setAt] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  if (use(Find)) return null;
  const move = (e: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const next = roundFrom(FEATURES.length, at, step);
    setAt(next);
    list.current?.querySelectorAll<HTMLElement>("[role=tab]")[next]?.focus();
  };
  return (
    <div className="mt-6 grid grid-cols-[14rem_minmax(0,1fr)] gap-2 rounded-card bg-surface p-2 inset-ring inset-ring-line-soft @max-[720px]/settings:grid-cols-1">
      <div
        ref={list}
        role="tablist"
        aria-label="What nit Pro adds"
        aria-orientation="vertical"
        className="flex flex-col gap-0.5"
      >
        {FEATURES.map((f, i) => (
          <button
            key={f.name}
            type="button"
            role="tab"
            id={`pro-tab-${i}`}
            aria-selected={i === at}
            aria-controls="pro-scene"
            tabIndex={i === at ? 0 : -1}
            onClick={() => setAt(i)}
            onKeyDown={move}
            className="group flex flex-col rounded-control px-3 py-1.5 text-left hover:bg-hover aria-selected:bg-selected"
          >
            <span className="flex h-5 w-full items-center gap-2 text-body font-medium text-ink-2 group-aria-selected:text-ink">
              <span className="min-w-0 flex-1 truncate">{f.name}</span>
              <Kbd {...(f.action !== undefined ? { action: f.action } : {})} quiet />
            </span>
            {i === at ? <span className="pt-0.5 pb-1 text-caption text-pretty text-ink-2">{f.text}</span> : null}
          </button>
        ))}
      </div>
      {/* Every scene takes its place in one cell, so the page keeps its height from one to the next. */}
      <div
        id="pro-scene"
        role="tabpanel"
        aria-labelledby={`pro-tab-${at}`}
        className="settings-code grid min-w-0 overflow-hidden rounded-control bg-page py-2"
      >
        {FEATURES.map((f, i) => (
          <div
            key={f.name}
            inert={i !== at}
            className={`[grid-area:1/1] min-w-0 transition-opacity duration-150 ${i === at ? "" : "opacity-0"}`}
          >
            {f.scene}
          </div>
        ))}
      </div>
    </div>
  );
}
