import { type HTMLAttributes, type ReactNode, type Ref, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { followMoving } from "~/shared/lib/async";
import { onDom } from "~/shared/lib/event";
import { DisposableStore } from "~/shared/lib/lifecycle";
import { Disclosure } from "./marks";

/**
 * Everything said under a line of the diff has one layout, whoever said it: your comment, a
 * finding of the co-review, a thread from GitHub, a check's annotation, a note. Two weights:
 *
 * - a card (`MessageCard` holding `Message`s) for what is read and answered;
 * - a line (`MessageLine`) for what is only there to know, which opens in place.
 *
 * One set of paddings for all of them, so they line up under each other whatever they are:
 *
 * Both run the whole width of the code, as an editor's own notes do: a hairline over and under,
 * no box, no corners and no gap round them. Where you are, the two hairlines take the accent.
 * Stacked under one line, each one's hairline over lies on the one under the message above
 * (`isStacked`): one line between them, never two. The first keeps off the code.
 *
 * - 12px from a message's edge to what it holds, on both sides and in every part (head, words,
 *   foot, composer). A control with a box of its own (an icon button, a ghost button) has that
 *   box 8px from the edge, so it is its glyph that lands by the 12px and not its box.
 * - 10px above and below a card's words, and 8px between the parts inside it.
 * - The words start under the mark, not beside it: they keep the card's whole width, which is
 *   what a narrow column of a split diff has least of.
 * - 720px at the widest (`MESSAGE_WIDTH`) for words that wrap, a line length that still reads. A
 *   line's one row runs the whole width: it shortens instead of wrapping, so a cap only cuts it off.
 *
 * The head is one line that shortens instead of wrapping, and the body is the only part that wraps.
 */

/** The widest the words said under a line get, where they wrap. */
const MESSAGE_WIDTH = "max-w-[720px]";

/** Who is speaking, in the 20px every message starts with. */
export const Mark = {
  /** A comment of yours that isn't posted yet. */
  you: (
    <span className="flex size-5 shrink-0 items-center justify-center" aria-hidden>
      <span className="size-2 rounded-full bg-orange" />
    </span>
  ),
  /** nit's co-review, or an agent of yours: a flat lozenge in the accent. */
  ai: (
    <span className="flex size-5 shrink-0 items-center justify-center" aria-hidden>
      <span className="size-2 rotate-45 bg-accent" />
    </span>
  ),
};

type FrameProps = HTMLAttributes<HTMLElement> & {
  focused?: boolean;
  ref?: Ref<HTMLElement>;
  children: ReactNode;
};

/** A message that is read and answered. `accent` marks one the co-review proposed. */
export function MessageCard({
  focused = false,
  accent = false,
  className = "",
  children,
  ref,
  ...props
}: FrameProps & { accent?: boolean }) {
  return (
    <section
      ref={ref}
      className={`@container/message overflow-x-clip border-y bg-canvas ${
        focused ? "border-accent" : accent ? "border-accent/45" : "border-line"
      } ${className}`}
      {...props}
    >
      <div className={MESSAGE_WIDTH}>{children}</div>
    </section>
  );
}

/** A reply inside its thread's card: no frame of its own, only the focus shown. */
export function ReplyFrame({ focused = false, className = "", children, ref, ...props }: FrameProps) {
  return (
    <section ref={ref} className={`${focused ? "bg-hover" : ""} ${className}`} {...props}>
      {children}
    </section>
  );
}

/**
 * One message: its mark, a head of one line (who, in what state, when; one chip and its actions
 * at the end), and under it whatever it says. Several in a card are a thread.
 */
export function Message({
  mark,
  name,
  state,
  time,
  chip,
  actions,
  children,
}: {
  mark: ReactNode;
  name: ReactNode;
  /** Beside the name, quieter: "Pending", "Lines 3–9". */
  state?: ReactNode;
  time?: ReactNode;
  /** The one thing to see at a glance. */
  chip?: ReactNode;
  /** At the head's end, always there: ones that came with the pointer would blink as the code scrolls under it. */
  actions?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="px-3 py-2.5">
      <div className="flex h-5 items-center gap-2.5 text-caption">
        {mark}
        <span className="flex min-w-0 flex-1 items-center gap-1.5">
          <span className="shrink-0 font-medium text-ink">{name}</span>
          {state ? <span className="min-w-0 truncate text-ink-3">{state}</span> : null}
          {time ? (
            <span className="shrink-0 text-ink-3 before:mr-1.5 before:content-['·'] @max-[18rem]/message:hidden">
              {time}
            </span>
          ) : null}
        </span>
        {chip ? <span className="flex shrink-0 items-center gap-1">{chip}</span> : null}
        {actions ? <span className="-my-1 -mr-1 flex shrink-0 items-center gap-0.5">{actions}</span> : null}
      </div>
      {children ? <div className="mt-2">{children}</div> : null}
    </div>
  );
}

/** A card's foot: what to do with it. No band and no rule: the card is the only box. */
export const MessageFoot = ({ children }: { children: ReactNode }) => (
  <div className="-mt-1 flex flex-wrap items-center px-1 pb-1.5">{children}</div>
);

/**
 * Something only there to know, as one quiet line on the same edge as the cards: a mark, what it
 * is, and its first words. When there is more (`children`), a click opens it in place.
 */
export function MessageLine({
  mark,
  label,
  text,
  trailing,
  open,
  onToggle,
  onClick,
  children,
}: {
  mark: ReactNode;
  label: ReactNode;
  text?: ReactNode;
  /** At the line's end: a count, or the one thing to do (a button there takes `-mr-1`, as a box does). */
  trailing?: ReactNode;
  open?: boolean;
  onToggle?: () => void;
  /** For a line that goes somewhere instead of opening. */
  onClick?: () => void;
  children?: ReactNode;
}) {
  const press = onToggle ?? onClick;
  return (
    <div className="border-y border-line-soft bg-inset text-caption">
      <div className="flex min-h-7 items-center gap-2 pr-3">
        <button
          type="button"
          aria-expanded={onToggle ? !!open : undefined}
          onClick={press}
          disabled={!press}
          className="flex min-h-7 min-w-0 flex-1 items-center gap-2.5 py-1 pl-3 text-left text-ink-3 outline-none enabled:hover:text-ink-2 focus-visible:text-ink-2 disabled:opacity-100"
        >
          <span className="flex size-5 shrink-0 items-center justify-center [&_svg]:size-3.5">{mark}</span>
          <span className="shrink-0 font-medium text-ink-2">{label}</span>
          {text && !open ? <span className="min-w-0 truncate">{text}</span> : null}
          {onToggle ? <Disclosure open={!!open} className="ml-auto" /> : null}
        </button>
        {trailing}
      </div>
      {open && children ? (
        <div className={`px-3 pt-0.5 pb-2.5 text-body text-ink-2 ${MESSAGE_WIDTH}`}>{children}</div>
      ) : null}
    </div>
  );
}

/**
 * The two halves of a message's row in a split diff, each with the column it is in, and the layer
 * over the diff the message is drawn in.
 */
type Half = { row: HTMLElement; column: HTMLElement };
type Span = { layer: HTMLElement; frame: HTMLElement; root: Node; halves: [Half, Half] };

/**
 * Where a column shows a message: from the end of its line numbers to its own right edge. The
 * row doesn't say: it is as wide as the column's longest line and moves when the column is
 * scrolled sideways, and a message sized by it runs under whatever is beside the diff.
 */
function shown({ row, column }: Half) {
  return { left: row.getBoundingClientRect().left + column.scrollLeft, right: column.getBoundingClientRect().right };
}

/**
 * In a split diff the library gives a message the column of its side and clips what is wider,
 * and keeps an empty row of the same height in the other column. Those two rows together are
 * where the message can be as wide as the diff: this finds them from the message's own place,
 * and the layer over the diff (made the first time) that it is drawn in. Null in a unified diff.
 */
function spanOf(el: HTMLElement): Span | null {
  const row = el.closest<HTMLElement>("[slot]")?.assignedSlot?.closest<HTMLElement>("[data-line-annotation]");
  const pre = row?.closest("pre");
  if (!row || pre?.getAttribute("data-diff-type") !== "split") return null;
  const key = row.getAttribute("data-line-annotation");
  const other = [...pre.querySelectorAll<HTMLElement>("[data-line-annotation]")].find(
    (r) => r !== row && r.getAttribute("data-line-annotation") === key,
  );
  const root = pre.getRootNode();
  const frame = root instanceof ShadowRoot ? root.host.parentElement : null;
  const [column, beside] = [row.closest<HTMLElement>("code"), other?.closest<HTMLElement>("code")];
  if (!other || !frame || !column || !beside) return null;
  let layer = frame.querySelector<HTMLElement>(":scope > [data-message-layer]");
  if (!layer) {
    layer = document.createElement("div");
    layer.setAttribute("data-message-layer", "");
    layer.style.cssText = "position:absolute;inset:0;pointer-events:none;z-index:1";
    frame.append(layer);
  }
  return {
    layer,
    frame,
    root,
    halves: [
      { row, column },
      { row: other, column: beside },
    ],
  };
}

/**
 * Gives a message's row and the empty one beside it the height of the taller, so the two columns
 * stay level. The library does the same, but hears of the height a frame late: until then every
 * line under the message is higher in one column than in the other.
 */
function level([a, b]: Span["halves"]) {
  const tall = Math.max(...[a, b].map(({ row }) => row.firstElementChild?.getBoundingClientRect().height ?? 0));
  for (const { row } of [a, b]) row.style.setProperty("--diffs-annotation-min-height", `${tall}px`);
}

/**
 * Whether a message is drawn under another one on its line. The library gives each of a line's
 * messages its own element, all put in the line's one slot in order, so it is one when an element
 * before its own holds a message.
 */
export function isStacked(el: HTMLElement) {
  const own = el.closest<HTMLElement>("[slot]");
  const before = own?.assignedSlot?.assignedElements() ?? [];
  const at = own ? before.indexOf(own) : -1;
  if (own?.querySelector("[data-message-slot]") !== el && own?.contains(el)) return true;
  return before.slice(0, Math.max(0, at)).some((e) => e.querySelector("[data-message-slot]"));
}

/** The messages drawn over each diff, by the layer they are in. */
const placed = new WeakMap<HTMLElement, Set<() => void>>();

/**
 * Keeps `holder` drawn over the message's row in a split diff, or in `el` itself otherwise: once
 * now, whenever the diff redraws its rows, and frame by frame while something moves it (a scroll,
 * a pane or the message changing size). The library redraws in a frame callback that runs after
 * this one's, so without the redraws the message would be painted for a frame where its row was
 * before.
 */
function follow(el: HTMLDivElement, holder: HTMLDivElement) {
  let span: Span | null = null;
  let watched: Node | null = null;
  /** The place it was last given: read back from the element it would be spelled the browser's way. */
  let drawn = "";
  // Both are heard before the paint, so the message is never a frame behind its row.
  const placeNow = () => {
    place();
    following.wake();
  };
  const redrawn = new MutationObserver(placeNow);
  const resized = new ResizeObserver(placeNow);
  const following = followMoving(() => place());
  const sideways = new DisposableStore();
  const watch = ({ root, frame, halves }: Span) => {
    // The rows it was over are gone once the diff has drawn new ones.
    resized.disconnect();
    for (const part of [el, holder, ...halves.flatMap((h) => [h.row, h.column])]) resized.observe(part);
    if (watched === root) return;
    watched = root;
    // A column scrolls inside the diff's shadow root, and that never reaches the page.
    sideways.clear();
    sideways.add(onDom(root, "scroll", following.wake, { capture: true, passive: true }));
    redrawn.disconnect();
    redrawn.observe(root, { childList: true, subtree: true });
    // The rows on screen sit in a sticky box; its place and the room over it are two styles.
    for (const moved of [frame, frame.previousElementSibling])
      if (moved) redrawn.observe(moved, { attributes: true, attributeFilter: ["style"] });
  };
  /** Puts the message over its row; whether that moved it. */
  const place = (): boolean => {
    holder.toggleAttribute("data-stacked", isStacked(el));
    const was = span;
    if (!span?.halves.every((h) => h.row.isConnected)) span = spanOf(el);
    if (!span) {
      if (holder.parentElement !== el) {
        holder.style.cssText = drawn = "";
        el.style.height = "";
        el.append(holder);
        return true;
      }
      return false;
    }
    if (span !== was) watch(span);
    if (holder.parentElement !== span.layer) span.layer.append(holder);
    placed.set(span.layer, (placed.get(span.layer) ?? new Set()).add(place));
    const frame = span.layer.getBoundingClientRect();
    const a = shown(span.halves[0]);
    const b = shown(span.halves[1]);
    const left = Math.min(a.left, b.left);
    // Its own place gives the top: a line can hold several messages, one under the other.
    const top = el.getBoundingClientRect().top;
    const css = `position:absolute;pointer-events:auto;top:${Math.round(top - frame.top)}px;left:${Math.round(left - frame.left)}px;width:${Math.round(Math.max(a.right, b.right) - left)}px`;
    const isMoved = drawn !== css;
    if (isMoved) holder.style.cssText = drawn = css;
    // Its place in the column is as tall as it is drawn, which is what the library reads.
    const height = `${holder.offsetHeight}px`;
    if (el.style.height === height) return isMoved;
    el.style.height = height;
    level(span.halves);
    // Taller or shorter, it moves the lines under it, and the other messages on them.
    for (const other of placed.get(span.layer) ?? []) if (other !== place) other();
    return true;
  };
  place();
  resized.observe(el);
  resized.observe(holder);
  // A message coming or going above this one on its line makes it the first there, or not.
  const stacking = new MutationObserver(placeNow);
  const line = el.closest("[slot]")?.parentElement;
  if (line) stacking.observe(line, { childList: true });
  const scrolling = onDom(document, "scroll", following.wake, { capture: true, passive: true });
  return {
    dispose() {
      following.dispose();
      resized.disconnect();
      sideways.dispose();
      scrolling.dispose();
      redrawn.disconnect();
      stacking.disconnect();
      if (span) placed.get(span.layer)?.delete(place);
      holder.remove();
    },
  };
}

/**
 * Where a message on the diff is drawn, and nit's own type in place of the
 * code's. In a split diff it also lets the message be as wide as both columns: what it holds is
 * drawn in a layer over the diff, across the message's row and the empty row beside it, while its
 * own place in the column keeps the height. The message is followed there (`follow`), since
 * only layout knows where its row is; in a unified diff it stays where it is.
 */
export function MessageSlot({ children }: { children: ReactNode }) {
  const here = useRef<HTMLDivElement>(null);
  // What the message is drawn in: one element for its whole life, moved between its own place
  // and the layer, so what it holds (a composer's text, an open fold) is never mounted again.
  const [holder] = useState(() => {
    const div = document.createElement("div");
    div.className = "group/message";
    return div;
  });
  useLayoutEffect(() => {
    const el = here.current;
    if (!el) return;
    const following = follow(el, holder);
    return () => following.dispose();
  }, [holder]);
  // Under another message, a pixel up: its hairline over lies on that one's hairline under, so the
  // two share one line between them (`isStacked`). The first under its line keeps off the code.
  return (
    <div ref={here} data-message-slot="">
      {createPortal(<div className="font-sans group-data-[stacked]/message:-mt-px">{children}</div>, holder)}
    </div>
  );
}
