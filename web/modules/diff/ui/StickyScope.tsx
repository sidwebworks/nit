import { useEffect, useMemo, useState } from "react";
import { flushSync } from "react-dom";
import { CodeBlock, langFor } from "~/modules/highlight/ui/CodeBlock";
import { disposableTimeout, scheduleAtNextFrame } from "~/shared/lib/async";
import { onDom } from "~/shared/lib/event";
import { MutableDisposable } from "~/shared/lib/lifecycle";
import type { Symbol as Sym } from "~/shared/server/code";
import { Scopes } from "../scopes";

/** Lines are drawn a moment after the file is: measured again this long after. */
const SETTLE_MS = 250;

const MAX_LINES = 3;

/** How a line is drawn in the diff, so its pinned copy matches: the gutter's and the code's colours, and the change bar. */
type Paint = { gutter: string; number: string; code: string; bar: string | null };
/** A pinned line. `offset` is below zero while the end of its scope pushes it out of the top. */
type Pin = { symbol: Sym; offset: number; paint: Paint | undefined };
type Shown = {
  symbols: Sym[];
  key: string;
  pins: Pin[];
  gutter: number;
  pad: number;
  lineHeight: number;
  /** The gap the diff opens with, while it is in view: it names the scope itself, and nothing is pinned over it. */
  gap: { symbol: Sym; top: number; height: number; left: number } | null;
};

// The new side's lines: not the split view's old column, not a removed line.
const NEW_SIDE = "code:not([data-deletions])";
const LINES = `${NEW_SIDE} [data-line]:not([data-line-type="change-deletion"])`;

/** The line drawn across `y` pixels below the top of the scroller. Lines come in order, so this stops early. */
function lineAt(lines: NodeListOf<HTMLElement>, top: number, y: number) {
  for (const row of lines) {
    const box = row.getBoundingClientRect();
    if (box.bottom <= top + y + 1) continue;
    return { row, line: Number(row.dataset["line"]), top: box.top - top, bottom: box.bottom - top, box };
  }
  return null;
}

/**
 * The folded lines above the first line of the diff, until they have scrolled off far enough for a pinned
 * line to take their place. `left` is where the new side's code starts, or after the gap's own words.
 */
function openingGap(
  root: ShadowRoot,
  lines: NodeListOf<HTMLElement>,
  first: NonNullable<ReturnType<typeof lineAt>>,
  view: DOMRect,
) {
  if (first.row !== lines[0] || first.top <= first.box.height) return null;
  const words = root.querySelector("[data-separator-first] [data-unmodified-lines]")?.getBoundingClientRect();
  const row = root.querySelector("[data-separator-first]")?.getBoundingClientRect();
  if (!words || !row?.height) return null;
  const code = first.box.left + (Number.parseFloat(getComputedStyle(first.row).paddingLeft) || 0);
  return { top: row.top - view.top, height: row.height, left: Math.max(code, words.right + 16) - view.left };
}

/** The colours line `line` has in the diff, when it's drawn (lines far off screen aren't). */
function paintOf(root: ShadowRoot, line: number): Paint | undefined {
  const code = root.querySelector(`${NEW_SIDE} [data-line="${line}"]`);
  const gutter = root.querySelector(`${NEW_SIDE} [data-column-number="${line}"]`);
  if (!code || !gutter) return undefined;
  const bar = getComputedStyle(gutter, "::before");
  return {
    gutter: getComputedStyle(gutter).backgroundColor,
    number: getComputedStyle(gutter).color,
    code: getComputedStyle(code).backgroundColor,
    bar: bar.content === "none" ? null : bar.backgroundColor,
  };
}

/**
 * The functions and classes the top of the view is inside, pinned above the code like an
 * editor's sticky scroll: a scope's first line stops at the top as it scrolls off, stays while
 * you're inside the scope, and is pushed out by the scope's last line. Click one to go to it.
 * `symbols` are the new side's; `source` its text.
 */
export function StickyScope({
  scroller,
  path,
  symbols,
  source,
  onJump,
}: {
  scroller: HTMLElement | null;
  path: string;
  symbols: Sym[] | null | undefined;
  source: string | null | undefined;
  onJump: (symbol: Sym) => void;
}) {
  const [shown, setShown] = useState<Shown | null>(null);
  const lines = useMemo(() => source?.split("\n") ?? [], [source]);

  useEffect(() => {
    if (!scroller || !symbols?.length) return setShown(null);
    // Outermost first, so the pinned lines nest top to bottom.
    const scopes = new Scopes(symbols);
    const paints = new Map<number, Paint>();
    // One measurement a frame, however many scrolls and resizes ask for it.
    const measuring = new MutableDisposable();
    const resize = new ResizeObserver(() => schedule());
    let watched: Element | null = null;
    const measure = () => {
      measuring.clear();
      const container = scroller.querySelector("diffs-container");
      // The code itself grows when lines are expanded (one gap, or the whole file) while the
      // scroller stays the size it was: watched too, or what was pinned stays where it was.
      if (container && container !== watched) {
        if (watched) resize.unobserve(watched);
        resize.observe(container);
        watched = container;
      }
      const root = container?.shadowRoot;
      const rows = root?.querySelectorAll<HTMLElement>(LINES);
      const top = scroller.getBoundingClientRect();
      const first = rows && lineAt(rows, top.top, 0);
      let next: Shown | null = null;
      const opening = root && rows && first ? openingGap(root, rows, first, top) : null;
      if (first && opening) {
        const symbol = scopes.last(first.line, (s) => s.nameLine < first.line);
        const gap = symbol ? { symbol, ...opening } : null;
        next = gap && {
          symbols,
          key: `gap:${symbol?.line}:${gap.top}:${gap.left}:${gap.height}`,
          pins: [],
          gutter: 0,
          pad: 0,
          lineHeight: first.box.height,
          gap,
        };
      } else if (root && rows && first) {
        const lineHeight = first.box.height;
        const pins: Pin[] = [];
        let after = 0;
        // Slot by slot: the scope that the line under each slot is inside.
        for (let slot = 0; slot < MAX_LINES; slot++) {
          const y = slot * lineHeight;
          const at = lineAt(rows, top.top, y);
          if (!at) break;
          const symbol = scopes.first(
            after,
            at.line,
            // Pinned from the moment its own line starts to go under the slot: nothing jumps.
            (s) => s.nameLine < at.line || (s.nameLine === at.line && at.top < y - 0.5),
          );
          if (!symbol) break;
          if (!paints.has(symbol.nameLine)) {
            const paint = paintOf(root, symbol.nameLine);
            if (paint) paints.set(symbol.nameLine, paint);
          }
          // The scope's last line pushes its pinned line up and out.
          const offset = at.line === symbol.endLine ? Math.min(0, at.bottom - (y + lineHeight)) : 0;
          pins.push({ symbol, offset, paint: paints.get(symbol.nameLine) });
          after = symbol.line;
          if (offset < 0) break;
        }
        if (pins.length) {
          const gutter = first.box.left - top.left;
          next = {
            symbols,
            key: `${gutter}:${lineHeight}:${pins.map((p) => `${p.symbol.line}/${p.symbol.name}/${p.offset}/${p.paint ? 1 : 0}`).join()}`,
            pins,
            gutter,
            pad: Number.parseFloat(getComputedStyle(first.row).paddingLeft) || 0,
            lineHeight,
            gap: null,
          };
        }
      }
      // Drawn in the same frame as the scroll it answers, or the pinned line trails the code.
      flushSync(() => setShown((prev) => (prev?.key === next?.key && prev?.symbols === next?.symbols ? prev : next)));
    };
    const schedule = () => {
      if (!measuring.value) measuring.value = scheduleAtNextFrame(measure);
    };
    const scrolling = onDom(scroller, "scroll", schedule, { passive: true });
    resize.observe(scroller);
    // Lines are drawn a moment after the file is: look again once they're in.
    const settling = disposableTimeout(schedule, SETTLE_MS);
    schedule();
    return () => {
      scrolling.dispose();
      resize.disconnect();
      settling.dispose();
      measuring.dispose();
    };
  }, [scroller, symbols]);

  // Measured in another file: its lines aren't pinned over this one while this one is measured.
  if (shown?.symbols !== symbols || !shown) return null;
  const lang = langFor(path);
  if (shown.gap) {
    const { symbol, top, height, left } = shown.gap;
    return (
      <div className="pointer-events-none absolute inset-0 z-10 overflow-hidden">
        <button
          type="button"
          title={`Go to ${symbol.name}`}
          onClick={() => onJump(symbol)}
          className="pointer-events-auto absolute right-3.5 flex items-center opacity-70 hover:opacity-100"
          style={{ top, height, left }}
        >
          <span className="min-w-0 truncate text-left">
            <CodeBlock source={(lines[symbol.nameLine - 1] ?? symbol.name).trim()} lang={lang} />
          </span>
        </button>
      </div>
    );
  }
  const last = shown.pins[shown.pins.length - 1];
  return (
    <div className="sticky-scope pointer-events-none absolute inset-x-0 top-0 z-10">
      <div
        className="pointer-events-auto overflow-hidden bg-page shadow-hairline-b"
        style={{ height: shown.pins.length * shown.lineHeight + (last?.offset ?? 0) }}
      >
        {shown.pins.map(({ symbol: s, offset, paint }, i) => (
          <button
            key={`${s.line}:${s.name}`}
            type="button"
            title={`Go to ${s.name}`}
            onClick={() => onJump(s)}
            className="group relative flex w-full overflow-hidden bg-page text-left"
            style={{
              height: shown.lineHeight,
              lineHeight: `${shown.lineHeight}px`,
              // A line being pushed out slides under the one above it.
              zIndex: shown.pins.length - i,
              transform: offset ? `translateY(${offset}px)` : undefined,
            }}
          >
            <span
              className="relative shrink-0 pr-[1ch] text-right font-mono text-ink-3 tabular-nums group-hover:text-ink"
              style={{
                width: shown.gutter,
                fontSize: "var(--code-size, 12.5px)",
                background: paint?.gutter,
                color: paint?.number,
              }}
            >
              {paint?.bar ? (
                <span aria-hidden className="absolute inset-y-0 left-0 w-1" style={{ background: paint.bar }} />
              ) : null}
              {s.nameLine}
            </span>
            <span className="min-w-0 flex-1 truncate" style={{ paddingLeft: shown.pad, background: paint?.code }}>
              <CodeBlock source={lines[s.nameLine - 1] ?? s.name} lang={lang} />
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}
