import { useQuery } from "@tanstack/react-query";
import { type CSSProperties, useEffect, useEffectEvent, useRef } from "react";
import { createPortal } from "react-dom";
import { useShowCommit } from "~/modules/launchpad/open-other";
import { ago } from "~/shared/lib/date";
import { count, shortSha } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import { commitQuery } from "~/shared/server/query";
import { Button } from "~/ui/Button";
import { GitCommit } from "~/ui/icons";
import { Spinner } from "~/ui/marks";

/** Where a popover points, in the window's own coordinates. */
export type PopoverAnchor = { left: number; top: number; bottom: number; right: number };

const WIDTH = 380;
const MARGIN = 8;
const GAP = 6;
const MOST_HEIGHT = 460;

/**
 * What a commit is and what it changed, in a popover over the words that named it: a blame label
 * or the status bar. A click on the blame words opens this, not a review; the button reviews the
 * commit on its own, or shows it among this review's commits when it is one of them.
 */
export function CommitPopover({ sha, anchor, onClose }: { sha: string; anchor: PopoverAnchor; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const query = useQuery(commitQuery(sha));
  const { opening, isListed, show } = useShowCommit();
  const close = useEffectEvent(onClose);

  useEffect(() => {
    ref.current?.focus();
  }, []);

  useEffect(() => {
    const outside = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) close();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      close();
    };
    const resize = () => close();
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", key, true);
    window.addEventListener("resize", resize);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("keydown", key, true);
      window.removeEventListener("resize", resize);
    };
  }, []);

  const above = anchor.top > window.innerHeight / 2;
  const width = Math.min(WIDTH, window.innerWidth - MARGIN * 2);
  const left = Math.max(MARGIN, Math.min(anchor.left, window.innerWidth - width - MARGIN));
  const room = above ? anchor.top : window.innerHeight - anchor.bottom;
  const style: CSSProperties = {
    left,
    width,
    maxHeight: Math.min(MOST_HEIGHT, Math.max(160, room - GAP - MARGIN)),
    ...(above ? { bottom: window.innerHeight - anchor.top + GAP } : { top: anchor.bottom + GAP }),
  };
  const described = query.data?.commit;
  const size = query.data?.size;
  const files = size?.files.length ?? 0;
  return createPortal(
    <div
      ref={ref}
      data-modal
      role="dialog"
      tabIndex={-1}
      aria-label={`Commit ${shortSha(sha)}`}
      className="fixed z-50 flex flex-col overflow-hidden rounded-card bg-overlay text-body text-ink shadow-pop outline-none pop"
      style={style}
    >
      <header className="flex h-8 shrink-0 items-center gap-1.5 px-3 text-caption shadow-hairline-b">
        <GitCommit width={12} height={12} className="text-ink-3" />
        <span className="font-mono text-ink-2">{shortSha(sha)}</span>
        {described ? (
          <span className="ml-auto truncate pl-3 text-ink-3">
            {described.author} · {ago(described.at)}
          </span>
        ) : null}
      </header>
      {query.isError ? (
        <p className="p-3 text-body text-ink-3">{reasonOf(query.error)}</p>
      ) : !described || !size ? (
        <p className="flex items-center gap-2 p-3 text-body text-ink-3">
          <Spinner /> Reading the commit…
        </p>
      ) : (
        <div className="min-h-0 flex-1 overflow-auto overscroll-none p-3">
          <h2 className="text-body font-medium text-pretty">{described.subject}</h2>
          {described.body ? (
            <p className="mt-1 max-h-24 overflow-auto overscroll-none whitespace-pre-wrap text-caption text-ink-2">
              {described.body}
            </p>
          ) : null}
          <p className="mt-2 flex items-center gap-2 text-caption tabular-nums text-ink-3">
            <span>
              {files} {files === 1 ? "file" : "files"}
            </span>
            {size.add ? <span className="text-green-ink">+{count(size.add)}</span> : null}
            {size.del ? <span className="text-red-ink">−{count(size.del)}</span> : null}
          </p>
          {size.files.length ? (
            <ul className="mt-1.5 max-h-48 overflow-auto overscroll-none border-y border-line-soft py-1 text-caption">
              {size.files.map((file) => (
                <li key={file.path} className="flex items-center gap-2 px-0.5 py-0.5">
                  <span className="min-w-0 flex-1 truncate font-mono text-ink-2" title={file.path}>
                    {file.path}
                  </span>
                  <span className="w-10 shrink-0 text-right tabular-nums text-green-ink">
                    {file.add ? `+${count(file.add)}` : null}
                  </span>
                  <span className="w-10 shrink-0 text-right tabular-nums text-red-ink">
                    {file.del ? `−${count(file.del)}` : null}
                  </span>
                </li>
              ))}
            </ul>
          ) : null}
          <div className="mt-2 flex justify-end">
            <Button
              size="sm"
              tone="primary"
              loading={opening === sha}
              onClick={() => {
                onClose();
                show(sha);
              }}
            >
              {isListed(sha) ? "Show in Commits" : "Review it alone"}
            </Button>
          </div>
        </div>
      )}
    </div>,
    document.body,
  );
}
