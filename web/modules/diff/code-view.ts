import type { CodeViewHandle } from "@pierre/diffs/react";
import { type RefObject, useEffect, useMemo } from "react";
import { IReviewService } from "~/modules/review/review-service";
import { RunOnceScheduler, scheduleAtNextFrame } from "~/shared/lib/async";
import { onDom } from "~/shared/lib/event";
import { DisposableStore, type IDisposable, MutableDisposable, toDisposable } from "~/shared/lib/lifecycle";
import type { Side } from "~/shared/server/wire";
import { useService } from "~/shared/state/service";
import { getState, type Point, setState, subscribeToStore, useStore } from "~/shared/state/state";

/** How near the pane's top or bottom the cursor row can be before nit scrolls to show it. */
const EDGE = 48;

/** The code rows CodeView has drawn: Pierre draws them inside a shadow root. */
function drawnRows(selector = "[data-line]") {
  const root = document.querySelector("diffs-container")?.shadowRoot;
  return [...(root?.querySelectorAll<HTMLElement>(selector) ?? [])];
}

/**
 * Pierre's own rule (getAnnotationSide): a change row's type names its side; any other row
 * takes its column's, where only the split view's old column has data-deletions.
 */
export function sideOf(row: HTMLElement): Side {
  const type = row.dataset["lineType"];
  if (type === "change-deletion") return "deletions";
  if (type === "change-addition") return "additions";
  return row.closest("[data-deletions]") ? "deletions" : "additions";
}

/** The review's own diff in the pane: a peek in it is a diff of its own, in the light DOM under it. */
export const rootIn = (scroller: HTMLElement) => () => {
  const root = scroller.querySelector("diffs-container")?.shadowRoot;
  return root ? [root] : [];
};

/**
 * Keeps what nit draws on Pierre's rows (search marks, whose lines they are) drawn: `paint` runs
 * now, then once a frame while rows change in the diffs `roots` finds. Pierre draws only the rows
 * near the screen, anew as you scroll, unfold and switch files, and gives a row it reuses another
 * line by its attributes (`attributes`, for a paint that reads them). A new diff comes when the
 * file or the view changes, which goes through the store; the rest of the page paints nothing.
 */
export function watchRows(
  roots: () => readonly ShadowRoot[],
  paint: (roots: readonly ShadowRoot[]) => void,
  attributes: readonly string[] = [],
): IDisposable {
  const watched = new WeakSet<ShadowRoot>();
  const painting = new MutableDisposable();
  const looking = new MutableDisposable();
  const repaint = () => {
    painting.value = scheduleAtNextFrame(() => paint(roots()));
  };
  const rows = new MutationObserver(repaint);
  const attach = () => {
    let isAdded = false;
    for (const root of roots())
      if (!watched.has(root)) {
        watched.add(root);
        rows.observe(root, {
          childList: true,
          subtree: true,
          ...(attributes.length ? { attributes: true, attributeFilter: [...attributes] } : {}),
        });
        isAdded = true;
      }
    if (isAdded) repaint();
  };
  const off = subscribeToStore(() => {
    looking.value = scheduleAtNextFrame(attach);
  });
  attach();
  paint(roots());
  return toDisposable(() => {
    off();
    rows.disconnect();
    painting.dispose();
    looking.dispose();
  });
}

/** The drawn row for one side + line number. */
export function findRow(side: Side, line: number) {
  return drawnRows(`[data-line="${line}"]`).find((r) => sideOf(r) === side);
}

/** How many frames the line menu waits for the cursor's row to be drawn after scrolling to it. */
const MENU_TRIES = 10;

/**
 * The menu of the cursor's line, from the keyboard (Shift+F10): opened under the line's start, as
 * a right-click there would open it. The line is brought into view first: one scrolled away may
 * not be drawn (CodeView draws only the rows near the screen), and the menu needs its row.
 */
export function openLineMenu() {
  const s = getState();
  const at = s.browse ? { side: "additions" as const, line: s.browse.line } : s.cursor;
  if (!at) return;
  code.reveal?.(at);
  let tries = MENU_TRIES;
  const open = () => {
    const row = findRow(at.side, at.line);
    if (row) openMenuAt(row);
    else if (tries-- > 0) scheduleAtNextFrame(open);
  };
  open();
}

function openMenuAt(row: HTMLElement) {
  const box = row.getBoundingClientRect();
  row.dispatchEvent(
    new MouseEvent("contextmenu", {
      bubbles: true,
      composed: true,
      cancelable: true,
      button: 2,
      clientX: box.left,
      clientY: box.bottom,
    }),
  );
}

/** A code row's height at a code size (Settings): the same rounding as --diffs-line-height in styles/code.css. */
const lineHeightOf = (size: number) => Math.ceil(size * 1.6);

export function useCodeMetrics() {
  const size = useStore((s) => s.prefs.fontSize);
  // The same object while the size is: CodeView measures its rows again for new metrics.
  return useMemo(() => ({ lineHeight: lineHeightOf(size) }), [size]);
}

export const CODE_SCROLL = "h-full overflow-auto overscroll-none [contain:strict] [overflow-anchor:none]";

// biome-ignore lint/suspicious/noExplicitAny: either pane's CodeView, whatever its annotations
type AnyCodeView = CodeViewHandle<any, undefined>;

/**
 * Brings a line into view in a CodeView: a drawn row gets the usual centre-or-nudge; CodeView
 * only draws rows near the viewport, so a far line is centred by CodeView itself.
 */
export function revealIn(view: AnyCodeView | null, id: string, line: number, side?: Side) {
  if (findRow(side ?? "additions", line)) revealLine(side ?? "additions", line, 0);
  else {
    // Laid out as it is now first: a line unfolded a moment ago has no place to scroll to yet.
    view?.getInstance()?.render(true);
    view?.scrollTo({
      type: "line",
      id,
      lineNumber: line,
      ...(side ? { side } : {}),
      align: "center",
      behavior: "instant",
    });
    // Drawn there now: CodeView's own draw is a frame on, and where it was would be seen first.
    view?.getInstance()?.render(true);
  }
}

function revealLine(side: "additions" | "deletions", line: number, tries = 10) {
  const el = findRow(side, line);
  const scroller = document.querySelector<HTMLElement>("[data-diff-scroll]");
  if (!el || !scroller) {
    if (tries > 0) scheduleAtNextFrame(() => revealLine(side, line, tries - 1));
    return;
  }
  const row = el.getBoundingClientRect();
  const box = scroller.getBoundingClientRect();
  // The room kept under the code for a card at the window's foot (overlays.css): a line there is hidden.
  const foot = box.bottom - (Number.parseFloat(getComputedStyle(scroller).paddingBottom) || 0) - EDGE;
  if (row.bottom < box.top || row.top > box.bottom)
    scroller.scrollTop += row.top - box.top - (box.height - row.height) / 2;
  else if (row.top < box.top + EDGE) scroller.scrollTop -= box.top + EDGE - row.top;
  else if (row.bottom > foot) scroller.scrollTop += row.bottom - foot;
}

/** The code on screen, while a pane shows code: the page's keys reach it without loading it. */
export const code: {
  /** Pages it by `pages` of its height (Space, Ctrl+F, Ctrl+D). */
  page: ((pages: number) => void) | null;
  /** Scrolls a line into view, drawn or not. */
  reveal: ((at: Point) => void) | null;
} = { page: null, reveal: null };

/** Makes this pane's code, CodeView item `id`, the one the page keys scroll while it is mounted. */
export function usePagedCode(view: RefObject<AnyCodeView | null>, id: string | undefined) {
  const review = useService(IReviewService);
  useEffect(() => {
    if (!id) return;
    const mine = (pages: number) => scrollCode(review, view.current, id, pages);
    // A file outside the review has one side: CodeView takes no side for it.
    const reveal = (at: Point) => revealIn(view.current, id, at.line, getState().browse ? undefined : at.side);
    code.page = mine;
    code.reveal = reveal;
    return () => {
      if (code.page === mine) code.page = null;
      if (code.reveal === reveal) code.reveal = null;
    };
  }, [review, view, id]);
}

/** The line drawn at a point of the window, in the column under it. */
function lineAt(x: number, y: number): Point | null {
  const row = drawnRows().find((r) => {
    const b = r.getBoundingClientRect();
    return x >= b.left && x <= b.right && y >= b.top && y < b.bottom;
  });
  return row ? { side: sideOf(row), line: Number(row.dataset["line"]) } : null;
}

/** The line of the diff an event is on, if it is on one. */
export function lineOf(e: Event): Point | null {
  const row = e
    .composedPath()
    .find((n): n is HTMLElement => n instanceof HTMLElement && n.matches("[data-line]") && !n.isContentEditable);
  return row ? { side: sideOf(row), line: Number(row.dataset["line"]) } : null;
}

/** Puts the cursor on a line without drawing it there: where the keys go on from. */
export const restCursor = (at: Point) => setState({ cursor: at, quietCursor: at, anchor: null });

/** How long the code is still after your scroll before the cursor comes along. */
const SETTLED_MS = 120;

/**
 * A cursor that isn't drawn comes along when you scroll its line out of sight: to the line under
 * the pointer, else the first one on screen. So c and ↓ act on the code you see, never on a line
 * far above it. One that is drawn is a line you picked: it stays.
 *
 * Only your own scrolling counts. nit's (a jump to a line it has yet to draw) follows the cursor.
 */
export function followScroll(scroller: HTMLElement): IDisposable {
  let pointer: { x: number; y: number } | null = null;
  const follow = () => {
    const s = getState();
    if (!s.cursor || s.cursor !== s.quietCursor || s.browse || s.editing || s.asking || s.suggesting) return;
    const box = scroller.getBoundingClientRect();
    if (cursorOnScreen(box)) return;
    const next = (pointer && lineAt(pointer.x, pointer.y)) ?? topLine(box)?.point;
    if (next) restCursor(next);
  };
  const settled = new RunOnceScheduler(follow, SETTLED_MS);
  // A key pressed before then acts on the code on screen too: heard before the key's own action.
  const early = () => {
    if (!settled.isScheduled) return;
    settled.cancel();
    follow();
  };
  // The scroll bar, or the minimap beside it: no line is under the pointer.
  const onBar = (e: PointerEvent) =>
    e.target === scroller || (e.target instanceof Element && e.target.closest("[data-minimap]") !== null);
  const barred = (e: PointerEvent) => {
    if (!e.buttons || !onBar(e)) return;
    pointer = null;
    settled.schedule();
  };
  const store = new DisposableStore();
  store.add(settled);
  store.add(
    onDom(
      scroller,
      "wheel",
      (e) => {
        pointer = { x: e.clientX, y: e.clientY };
        settled.schedule();
      },
      { passive: true },
    ),
  );
  // Each scroll of the same push starts the wait over; one that comes later is not yours.
  store.add(onDom(scroller, "scroll", () => settled.isScheduled && settled.schedule(), { passive: true }));
  store.add(onDom(document, "keydown", early, true));
  store.add(onDom(document, "pointerdown", barred));
  store.add(onDom(document, "pointermove", barred));
  return store;
}

/** Below this pane width a split diff has no room for two columns of code: it shows unified. */
export const SPLIT_MIN = 700;
/** Whether the diff on screen has room for a split view: Toggle split is off while it hasn't. */
export const doesSplitFit = () => getState().splitFits;
/** The diff pane says whether its width fits two columns, as it resizes. */
export function setSplitFits(fits: boolean) {
  if (fits !== getState().splitFits) setState({ splitFits: fits });
}

/** The cursor line and how far below the code's top it is, when it is on screen. */
function cursorOnScreen(box: DOMRect) {
  const s = getState();
  const point = s.browse ? { side: "additions" as const, line: s.browse.line } : s.cursor;
  const row = point && findRow(point.side, point.line)?.getBoundingClientRect();
  return point && row && row.top >= box.top && row.bottom <= box.bottom ? { point, at: row.top - box.top } : null;
}

/** The first line below the scope lines at the top of the code, and how far down it is. */
function topLine(box: DOMRect) {
  let top: { point: Point; at: number } | null = null;
  for (const r of drawnRows()) {
    const at = r.getBoundingClientRect().top - box.top;
    if (at >= EDGE && (!top || at < top.at)) top = { point: { side: sideOf(r), line: Number(r.dataset["line"]) }, at };
  }
  return top;
}

/**
 * Scrolls the code by `pages` of its height (negative goes up), the cursor line with it, as Vim's
 * Ctrl+F and Ctrl+D do: the line a page on from the cursor takes the cursor's place on screen, so
 * ↓ or c goes on from the code you see. A cursor you scrolled away from starts at the top line.
 */
function scrollCode(review: IReviewService, view: AnyCodeView | null, id: string, pages: number) {
  const scroller = document.querySelector<HTMLElement>("[data-diff-scroll]");
  if (!scroller) return;
  const box = scroller.getBoundingClientRect();
  const from = view ? (cursorOnScreen(box) ?? topLine(box)) : null;
  const rows = Math.round((Math.abs(pages) * box.height) / lineHeightOf(getState().prefs.fontSize));
  const next = from && review.cursorFrom(from.point, Math.sign(pages) * Math.max(1, rows));
  if (!view || !from || !next) {
    // A picture has no lines: only the scroll.
    scroller.scrollTop += Math.sign(pages) * Math.round(Math.abs(pages) * box.height);
    return;
  }
  view.scrollTo({
    type: "line",
    id,
    lineNumber: next.line,
    ...(getState().browse ? {} : { side: next.side }),
    align: "start",
    // Off the edges, where the cursor's own reveal would scroll again.
    offset: Math.min(Math.max(from.at, EDGE), box.height - 2 * EDGE),
    behavior: "instant",
  });
  // Drawn now, not next frame, so the next key finds the rows where they are.
  view.getInstance()?.render(true);
  review.putCursor(next);
}

// Inside Pierre's shadow root: the cursor row, quiet separators, the comment gutter button, and
// search marks (ui/marks.tsx).
export const DIFF_CSS = `
* { font-style: normal !important; } /* themes italicise comments and keywords; nit doesn't */
/* A theme's comments can be too faint to read (Material's are 1.1:1 on a changed word): text has a
   least lightness in a dark theme and a most in a light one, more so on the words that changed. */
[data-line] { --dimmest: 0.56; --palest: 0.62; }
[data-diff-span] { --dimmest: 0.72; --palest: 0.48; }
[data-line] span { color: light-dark(
  oklch(from var(--diffs-token-light, var(--diffs-light)) min(l, var(--palest)) c h / max(alpha, 0.85)),
  oklch(from var(--diffs-token-dark, var(--diffs-dark)) max(l, var(--dimmest)) c h / max(alpha, 0.85))); }
[data-code] { scrollbar-width: thin; overscroll-behavior-x: none; } /* as every other (styles/base.css), which can't reach in here */
/* Whose lines (line-marks.ts): a picked person's in their colour, the one pointed at in a plain one. Before the
   selected line's rule, which wins. */
[data-line][data-nit-who] { --who: var(--ink-3); box-shadow: inset 2px 0 0 var(--who), inset 0 0 0 999px color-mix(in oklch, var(--who) 14%, transparent); }
[data-line][data-nit-who="0"] { --who: var(--who-0); } [data-line][data-nit-who="1"] { --who: var(--who-1); } [data-line][data-nit-who="2"] { --who: var(--who-2); }
[data-line][data-nit-who="3"] { --who: var(--who-3); } [data-line][data-nit-who="4"] { --who: var(--who-4); } [data-line][data-nit-who="5"] { --who: var(--who-5); }
/* Who and when, after the code: drawn, not text, so copying the code leaves it out. It adds no
   height, so a split view's columns stay paired (each lays out its own rows): line-height 0 keeps
   the sans label from growing the mono line, and on an empty line (Pierre's <br>) it sits at the
   row's top instead of on a line of its own. */
[data-line][data-nit-blame]::after { content: attr(data-nit-blame); margin-left: 4ch; font-family: var(--diffs-header-font-family); font-size: 12px; line-height: 0; letter-spacing: 0; color: var(--ink-3); opacity: 0.75; white-space: pre; user-select: none; pointer-events: none; }
[data-line][data-nit-blame]:has(> br:only-child)::after { position: absolute; inset-block-start: 0; line-height: inherit; }
[data-line][data-nit-blame-hover]::after { opacity: 1; color: var(--ink-2); text-decoration: underline; text-underline-offset: 3px; }
[data-line][data-nit-blame-hover] { cursor: pointer; }
[data-line][data-selected-line] { box-shadow: inset 2px 0 0 var(--blue), inset 0 0 0 999px var(--blue-tint); }
[data-separator-content] { font-family: var(--diffs-header-font-family); font-size: 12px; letter-spacing: 0; color: var(--ink-3); }
[data-separator=line-info-basic] [data-expand-button] { border: 0; }
/* Its button comes once the whole file is read: the words start where they will with it. Pierre
   gives the button the width of the line numbers, or 32px under a finger. */
[data-separator=line-info-basic]:not([data-expand-index]) [data-separator-content] { margin-inline-start: 100%; }
@media (pointer: coarse) { [data-separator=line-info-basic]:not([data-expand-index]) [data-separator-content] { margin-inline-start: 32px; } }
button { transition: none; } /* a highlight is instant (styles/base.css) */
[data-expand-button] { color: var(--ink-3); }
@media (hover: hover) { [data-expand-button]:hover { color: var(--ink); background-color: var(--hover); } }
[data-expand-button]:focus-visible { outline: 1px solid var(--accent); outline-offset: -1px; } /* (expanders.ts) the page's focus ring (styles/base.css), which can't reach in here */
[data-gutter-utility-slot] button { background: var(--accent-solid); color: var(--on-accent); border-radius: 4px; box-shadow: 0 1px 2px oklch(0 0 0 / 0.25); }
[data-nit-hover] { background-color: var(--selected); border-radius: 2px; }
[data-nit-link] { text-decoration: underline; text-underline-offset: 3px; cursor: pointer; }
::highlight(nit-find) { background-color: color-mix(in oklch, var(--orange) 30%, transparent); }
`;

/** Numbers that only go up, from 1: each call returns the next. */
export function createCounter() {
  let count = 0;
  return () => ++count;
}

/** FNV-1a over the text, in base 36: enough to tell one patch (or one file's text) from the next. */
export function hashText(text: string) {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 0x01000193);
  return (hash >>> 0).toString(36);
}
