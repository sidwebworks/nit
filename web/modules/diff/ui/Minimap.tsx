import type { DiffLineAnnotation, FileDiffMetadata } from "@pierre/diffs";
import type { CodeViewHandle } from "@pierre/diffs/react";
import { type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { changeRuns } from "~/modules/review/lines";
import { onDom } from "~/shared/lib/event";
import type { Side } from "~/shared/server/wire";

/** `who`: a picked person's lines (their place among the picked), drawn on their side in their colour. */
type Mark = { side: Side | "note"; top: number; height: number; who?: number };
/** Lines a picked person wrote, one side, from line to line. */
type PersonRun = { side: Side; start: number; end: number; at: number };
type Note = Pick<DiffLineAnnotation<unknown>, "side" | "lineNumber">;

const NO_PEOPLE: readonly PersonRun[] = [];

/** A one-line change in a long file is still something to see. */
const LEAST = 3;

/**
 * Marks that would cover one another drawn as one, side by side: a file of thousands of changes has
 * more of them than the minimap has lines to draw them on. `least`: what a mark is at least high.
 */
export function merged(marks: readonly Mark[], least: number): Mark[] {
  const out: Mark[] = [];
  const last = new Map<string, Mark>();
  for (const mark of marks) {
    const key = mark.who === undefined ? mark.side : `${mark.side}:${mark.who}`;
    const before = last.get(key);
    if (before && mark.side !== "note" && mark.top <= before.top + Math.max(before.height, least)) {
      before.height = Math.max(before.height, mark.top + mark.height - before.top);
      continue;
    }
    const own = { ...mark };
    out.push(own);
    last.set(key, own);
  }
  return out;
}

/** The same marks: a measure that moved nothing draws nothing again. */
const isSame = (a: readonly Mark[], b: readonly Mark[]) =>
  a.length === b.length &&
  a.every((m, i) => {
    const other = b[i];
    return !!other && m.side === other.side && m.who === other.who && m.top === other.top && m.height === other.height;
  });

/**
 * The whole file beside its code, in place of a scrollbar: what was removed on the left of it and
 * added on the right, a dot at each comment, the lines of the people picked in People in their
 * colours, and the part on screen lit. Each mark is where the
 * code really is, folds and comments counted. Press anywhere to go there, or drag.
 */
export function Minimap<T>({
  view,
  scroller,
  file,
  notes,
  people = NO_PEOPLE,
}: {
  view: RefObject<CodeViewHandle<T, undefined> | null>;
  scroller: HTMLElement | null;
  file: FileDiffMetadata;
  notes: readonly Note[];
  people?: readonly PersonRun[];
}) {
  const minimap = useRef<HTMLDivElement>(null);
  const lit = useRef<HTMLDivElement>(null);
  const [marks, setMarks] = useState<Mark[]>([]);
  // Read once for the file, not at every measure: a long file has thousands.
  const runs = useMemo(() => changeRuns(file), [file]);

  useEffect(() => {
    if (!scroller) return;
    const showOnScreen = () => {
      const { scrollTop, clientHeight, scrollHeight } = scroller;
      if (!lit.current) return;
      lit.current.style.height = `${(clientHeight / scrollHeight) * 100}%`;
      lit.current.style.top = `${(scrollTop / scrollHeight) * 100}%`;
      lit.current.hidden = clientHeight >= scrollHeight;
    };
    // How high the code was when it was last measured: nothing in it moves without that changing.
    let measuredAt = -1;
    const measure = () => {
      showOnScreen();
      const whole = scroller.scrollHeight;
      if (whole === measuredAt) return null;
      const code = view.current?.getInstance();
      const drawn = code?.getRenderedItems().find((item) => item.id === file.name);
      const from = code?.getTopForItem(file.name);
      if (drawn?.type !== "diff" || from === undefined) return null;
      const place = (side: Side, start: number, end: number) => {
        const a = drawn.instance.getLinePosition(start, side);
        const b = start === end ? a : drawn.instance.getLinePosition(end, side);
        return a && b ? { top: (from + a.top) / whole, height: (b.top + b.height - a.top) / whole } : null;
      };
      const next: Mark[] = [];
      for (const { side, start, end } of runs) {
        const at = place(side, start, end);
        if (at) next.push({ side, ...at });
      }
      for (const { side, start, end, at: who } of people) {
        const at = place(side, start, end);
        if (at) next.push({ side, who, ...at });
      }
      for (const { side, lineNumber } of notes) {
        const at = lineNumber ? place(side, lineNumber, lineNumber) : { top: 0, height: 0 };
        if (at) next.push({ side: "note", ...at });
      }
      measuredAt = whole;
      return merged(next, LEAST / Math.max(1, scroller.clientHeight));
    };
    const scrolling = onDom(scroller, "scroll", showOnScreen, { passive: true });
    // Heard once as it starts watching, then as unfolding, a comment opening or a narrower pane moves
    // the lines. Drawn in this frame, not the next: the marks would be seen beside the lines' old places.
    const resized = new ResizeObserver(() => {
      const next = measure();
      if (next) flushSync(() => setMarks((now) => (isSame(now, next) ? now : next)));
    });
    resized.observe(scroller);
    // The lines' own box too: the code's height follows it, a frame after for anyone watching only that.
    for (const el of scroller.querySelectorAll(":scope > *, :scope > * > *")) resized.observe(el);
    return () => {
      scrolling.dispose();
      resized.disconnect();
    };
  }, [view, scroller, file, runs, notes, people]);

  const drag = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !scroller || !minimap.current || !lit.current) return;
    e.preventDefault();
    const el = minimap.current;
    const box = el.getBoundingClientRect();
    const on = lit.current.getBoundingClientRect();
    // Taken by what is lit, it moves from where it is; pressed elsewhere, that place comes to the middle.
    const held = e.clientY >= on.top && e.clientY <= on.bottom ? e.clientY - on.top : on.height / 2;
    const go = (y: number) => {
      scroller.scrollTo({ top: ((y - held - box.top) / box.height) * scroller.scrollHeight });
    };
    go(e.clientY);
    el.setPointerCapture(e.pointerId);
    const moving = onDom(el, "pointermove", (m) => go(m.clientY));
    onDom(el, "lostpointercapture", () => moving.dispose(), { once: true });
  };
  return (
    <div
      ref={minimap}
      aria-hidden
      data-minimap=""
      onPointerDown={drag}
      onWheel={(e) => scroller?.scrollBy({ top: e.deltaY })}
      className="group/minimap absolute inset-y-0 right-0 z-20 w-3.5 touch-none bg-page shadow-hairline-l select-none"
    >
      <div
        ref={lit}
        className="absolute inset-x-0 min-h-6 bg-ink/14 group-hover/minimap:bg-ink/20 group-active/minimap:bg-ink/28"
      />
      {marks.map((m, i) => (
        <span
          // biome-ignore lint/suspicious/noArrayIndexKey: marks are only drawn, top to bottom
          key={i}
          className={`pointer-events-none absolute ${
            m.side === "note"
              ? "left-1 size-1.5 rounded-full bg-accent-ink ring-2 ring-page"
              : m.side === "additions"
                ? `right-0.5 w-1 ${m.who === undefined ? "bg-green" : ""}`
                : `left-0.5 w-1 ${m.who === undefined ? "bg-red" : ""}`
          }`}
          style={
            m.side === "note"
              ? { top: `min(${m.top * 100}%, 100% - 6px)` }
              : {
                  top: `${m.top * 100}%`,
                  height: `max(${m.height * 100}%, ${LEAST}px)`,
                  ...(m.who === undefined ? {} : { background: `var(--who-${m.who})` }),
                }
          }
        />
      ))}
    </div>
  );
}
