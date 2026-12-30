import { type ReactNode, useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { CommitPopover } from "~/modules/commits/ui/CommitPopover";
import { useShowCommit } from "~/modules/launchpad/open-other";
import { authorOf } from "~/modules/people/line-authors";
import { ago } from "~/shared/lib/date";
import { onDom } from "~/shared/lib/event";
import { DisposableStore } from "~/shared/lib/lifecycle";
import { shortSha } from "~/shared/lib/words";
import type { LineAuthors } from "~/shared/server/repo";
import { GitCommit } from "~/ui/icons";
import { Spinner } from "~/ui/marks";
import { sideOf } from "../code-view";

/**
 * The words blame draws after a line's code are a pseudo-element, which takes no pointer of its
 * own: they are found from where the pointer is past the end of the line's text. The pointer on
 * them shows the commit in a card; a click opens that commit's popover, where reviewing it on its
 * own is a button.
 */

/** Where a row's blame words are drawn, measured as `::after` lays them out (DIFF_CSS). */
function labelBox(row: HTMLElement, measure: CanvasRenderingContext2D) {
  const words = row.getAttribute("data-nit-blame");
  if (!words) return null;
  const after = getComputedStyle(row, "::after");
  const text = document.createRange();
  text.selectNodeContents(row);
  const lines = text.getClientRects();
  const end = lines[lines.length - 1];
  const box = row.getBoundingClientRect();
  const left =
    (end ? end.right : box.left + Number.parseFloat(getComputedStyle(row).paddingLeft)) +
    Number.parseFloat(after.marginLeft);
  measure.font = `${after.fontWeight} ${after.fontSize} ${after.fontFamily}`;
  return { left, right: left + measure.measureText(words).width, top: end ? end.top : box.top, bottom: box.bottom };
}

/** The row whose blame words are under the pointer, and where they are. */
function labelOn(e: MouseEvent, measure: CanvasRenderingContext2D) {
  const row = e
    .composedPath()
    .find((t): t is HTMLElement => t instanceof HTMLElement && t.hasAttribute("data-nit-blame"));
  const box = row && labelBox(row, measure);
  if (!row || !box) return null;
  const isOn =
    e.clientX >= box.left - 2 && e.clientX <= box.right + 2 && e.clientY >= box.top && e.clientY <= box.bottom;
  return isOn ? { row, box, side: sideOf(row), line: Number(row.dataset["line"]) } : null;
}

type Hovered = NonNullable<ReturnType<typeof labelOn>>;

export function BlameCard({ scroller, authors }: { scroller: HTMLElement | null; authors: LineAuthors | undefined }) {
  const [at, setAt] = useState<Hovered | null>(null);
  const [pinned, setPinned] = useState<{ sha: string; box: Hovered["box"] } | null>(null);
  const { opening } = useShowCommit();

  useEffect(() => {
    // What measures the words' width, made once while the card is on.
    const measure = document.createElement("canvas").getContext("2d");
    if (!scroller || !authors || !measure) return;
    const labelAt = (e: MouseEvent) => labelOn(e, measure);
    const listening = new DisposableStore();
    let lit: HTMLElement | null = null;
    const light = (row: HTMLElement | null) => {
      if (lit === row) return;
      lit?.removeAttribute("data-nit-blame-hover");
      row?.setAttribute("data-nit-blame-hover", "");
      lit = row;
    };
    const point = (next: Hovered | null) => {
      light(next?.row ?? null);
      setAt((now) => (now?.row === next?.row && now?.line === next?.line ? now : next));
    };
    const shaOf = (h: Hovered) => {
      const of = authorOf(authors, h.side, h.line);
      return of && "commit" in of ? of.commit.sha : null;
    };
    listening.add(onDom(scroller, "pointermove", (e) => point(labelAt(e)), { passive: true }));
    listening.add(onDom(scroller, "pointerleave", () => point(null)));
    listening.add(onDom(scroller, "scroll", () => point(null), { passive: true }));
    // A press on the words is theirs: the line under them isn't picked, nor the cursor moved.
    listening.add(
      onDom(
        scroller,
        "pointerdown",
        (e) => {
          if (e.button !== 0 || !labelAt(e)) return;
          e.stopPropagation();
          e.preventDefault();
        },
        true,
      ),
    );
    listening.add(
      onDom(
        scroller,
        "click",
        (e) => {
          const on = e.button === 0 ? labelAt(e) : null;
          if (!on) return;
          e.stopPropagation();
          const sha = shaOf(on);
          if (sha) setPinned({ sha, box: on.box });
        },
        true,
      ),
    );
    return () => {
      listening.dispose();
      light(null);
      setAt(null);
    };
  }, [scroller, authors]);

  if (pinned)
    return <CommitPopover key={pinned.sha} sha={pinned.sha} anchor={pinned.box} onClose={() => setPinned(null)} />;
  if (!at || !authors) return null;
  const of = authorOf(authors, at.side, at.line);
  if (!of) return null;
  const card = (body: ReactNode) =>
    createPortal(
      <div
        role="tooltip"
        className="pointer-events-none fixed z-50 w-max max-w-80 rounded-card bg-overlay px-3 py-2 text-caption text-ink shadow-pop"
        style={{ left: Math.round(at.box.left), top: Math.round(at.box.bottom + 4) }}
      >
        {body}
      </div>,
      document.body,
    );
  if ("uncommitted" in of) return card(<p className="text-ink-2">Not committed yet: it is in your checkout only.</p>);
  const person = authors.people[of.person];
  if (!person) return null;
  const { sha, subject, at: when } = of.commit;
  return card(
    <>
      <p className="flex items-baseline gap-1.5">
        <span className="font-medium">{person.name}</span>
        {person.handle ? <span className="text-ink-3">{person.handle}</span> : null}
        <span className="ml-auto pl-3 text-ink-3">{ago(when)}</span>
      </p>
      <p className="mt-0.5 line-clamp-3 text-ink-2">{subject}</p>
      <p className="mt-1.5 flex items-center gap-1.5 text-ink-3">
        {opening === sha ? <Spinner /> : <GitCommit width={12} height={12} />}
        <span className="font-mono">{shortSha(sha)}</span>
        <span>· click for the commit</span>
      </p>
    </>,
  );
}
