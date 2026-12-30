import { useMemo } from "react";
import { count } from "~/shared/lib/words";
import { ILayoutService } from "~/shared/services/layout-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { stats } from "../lines";
import { IReviewService } from "../review-service";
import { listedOf, shownOrderOf } from "../viewed-service";

/**
 * Focus mode (z): the diff alone, in a column. These are what it keeps of the rest of the review:
 * a rail of the files at its left edge, and a bar of the keys that move through it.
 */

/** A file's bar is as tall as its share of the changed lines, but never too thin to click. */
const MIN_BAR_PX = 4;

/**
 * Every file the file list shows, in its order, as a bar on the left edge: grey once viewed, the
 * open one lit, orange with comments of yours. A bar opens its file.
 */
export function FocusRail() {
  const review = useService(IReviewService);
  const files = useStore((s) => s.files);
  const prefs = useStore((s) => s.prefs);
  const data = useStore((s) => s.data);
  const categories = useStore((s) => s.categories);
  const viewed = useStore((s) => s.viewed);
  const current = useStore((s) => s.current);
  // Your own comments' files, as one string: typing a comment doesn't draw the rail again.
  const drafted = useStore((s) =>
    s.drafts
      .filter((d) => !d.proposal)
      .map((d) => d.path)
      .join("\n"),
  );
  const bars = useMemo(() => {
    const s = { files, prefs, data, categories, viewed };
    const commented = new Set(drafted.split("\n"));
    return shownOrderOf(s).flatMap((i) => {
      const file = files[i];
      if (!file) return [];
      const { add, del } = stats(file);
      return [{ index: i, name: file.name, add, del, commented: commented.has(file.name) }];
    });
  }, [files, prefs, data, categories, viewed, drafted]);
  return (
    <nav
      aria-label="Files"
      className="flex w-10 shrink-0 flex-col gap-[3px] overflow-y-auto overscroll-y-none bg-canvas px-1 py-3 shadow-hairline-r"
    >
      {bars.map((b) => {
        const open = b.index === current;
        const tone = open
          ? "bg-accent"
          : b.commented
            ? "bg-orange/70"
            : viewed.has(b.name)
              ? "bg-ink-3/45"
              : "bg-line-strong";
        return (
          <Tooltip key={b.name} label={`${b.name} · +${b.add} −${b.del}`} side="right">
            <button
              type="button"
              aria-label={b.name}
              aria-current={open || undefined}
              onClick={() => review.openFile(b.index)}
              className="group/bar flex w-full shrink-0 justify-center rounded-chip"
              style={{ flexGrow: Math.max(1, b.add + b.del), flexBasis: 0, minHeight: MIN_BAR_PX }}
            >
              <span
                className={`w-2 group-hover/bar:opacity-80 ${tone} ${open ? "" : "scale-x-50 group-hover/bar:scale-x-75"}`}
              />
            </button>
          </Tooltip>
        );
      })}
    </nav>
  );
}

/** The actions the bar names, by id, and what each does here. */
const HINTS: [string, string][] = [
  ["next-change", "change"],
  ["next-file", "file"],
  ["comment", "comment"],
  ["viewed", "viewed, next"],
];

/** Where you are, the keys that move you on, and how much of the review is viewed. */
export function FocusBar() {
  const layout = useService(ILayoutService);
  const files = useStore((s) => s.files);
  const prefs = useStore((s) => s.prefs);
  const data = useStore((s) => s.data);
  const categories = useStore((s) => s.categories);
  const viewed = useStore((s) => s.viewed);
  const current = useStore((s) => s.current);
  const done = useStore((s) => listedOf(s).viewed);
  // Among the files the rail shows: a hidden one isn't a step j takes. Worked out when the list
  // changes, not on each move.
  const order = shownOrderOf({ files, prefs, data, categories, viewed });
  const position = String(order.indexOf(current) + 1);
  const shown = order.length;
  return (
    <footer
      data-foot-bar
      className="flex h-8 shrink-0 items-center gap-4 px-4 text-caption text-ink-3 shadow-hairline-t"
    >
      <span className="tabular-nums">
        File <span className="text-ink-2">{position === "0" ? "–" : position}</span> of {count(shown)}
      </span>
      <span className="flex min-w-0 items-center gap-3 overflow-hidden @max-2xl/pane:hidden">
        {HINTS.map(([action, what]) => (
          <span key={action} className="flex shrink-0 items-center gap-1.5 whitespace-nowrap">
            <Kbd action={action} quiet />
            {what}
          </span>
        ))}
      </span>
      <span className="ml-auto flex shrink-0 items-center gap-2 tabular-nums">
        <span>
          <span className="text-ink-2">{count(done)}</span> of {count(files.length)} viewed
        </span>
        <span aria-hidden="true" className="h-1 w-16 overflow-hidden bg-line">
          <span
            className="block h-full origin-left bg-ink-2"
            style={{ transform: `scaleX(${files.length ? done / files.length : 0})` }}
          />
        </span>
      </span>
      <button
        type="button"
        onClick={() => layout.setFocusMode(false)}
        className="flex h-6 shrink-0 items-center gap-1.5 rounded-control px-1.5 text-ink-2 hover:bg-hover hover:text-ink"
      >
        Leave focus
        <Kbd action="focus" quiet />
      </button>
    </footer>
  );
}
