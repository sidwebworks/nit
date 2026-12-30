import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { AgentDesk } from "~/modules/ai/ui/AgentDesk";
import { CoReviewStatus } from "~/modules/ai/ui/CoReviewCard";
import { CommitPopover, type PopoverAnchor } from "~/modules/commits/ui/CommitPopover";
import { MergeChip } from "~/modules/files/ui/MergeChip";
import { PluginStatus } from "~/modules/plugins/ui/PluginStatus";
import { onPullRequest } from "~/modules/pull-request/review-post-service";
import { currentFileOf, IReviewService } from "~/modules/review/review-service";
import { RatingButton } from "~/modules/review/ui/RatingView";
import { IViewedService, listedOf } from "~/modules/review/viewed-service";
import { SecurityStatus } from "~/modules/security/ui/SecurityStatus";
import { IntelStatus } from "~/modules/symbols/ui/IntelStatus";
import { UpdateBadge } from "~/modules/updates/ui/UpdateBadge";
import { ago } from "~/shared/lib/date";
import { count } from "~/shared/lib/words";
import { blameQuery } from "~/shared/server/query";
import { showPane } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { isAiBusy, setState, useStore } from "~/shared/state/state";
import { GitCommit } from "~/ui/icons";
import { Spinner, statusItem } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";

const JOB = {
  review: "AI is reviewing",
  ask: "AI is answering",
  guide: "AI is ordering the files",
  learn: "AI is reading past reviews",
} as Record<string, string>;

/**
 * The review on the left: how far through it you are, what it takes, what stands in its way. The
 * file on the right: what AI does with it, the line you are on and its language. Each opens what
 * it is about. Between them, who last changed that line.
 */
export function StatusBar() {
  const inFile = useStore((s) => s.page === "files" && (s.files.length > 0 || s.browse !== null));
  return (
    <footer
      data-foot-bar
      className="@container/status relative z-20 flex h-6 shrink-0 items-center gap-3 bg-canvas px-1 whitespace-nowrap shadow-hairline-t"
    >
      <div className="flex shrink-0 items-center">
        <Viewed />
        {/* Said aloud when it comes in or changes. */}
        <span aria-live="polite" aria-atomic="true" className="flex shrink-0 items-center">
          <RatingButton />
        </span>
        <MergeChip />
      </div>
      <div className="flex min-w-0 flex-1 items-center overflow-hidden">{inFile ? <LineHistory /> : null}</div>
      <div className="flex shrink-0 items-center">
        <SecurityStatus />
        <PluginStatus />
        <Running />
        <CoReviewStatus />
        <Agent />
        {inFile ? (
          <>
            <Position />
            <Intel />
          </>
        ) : null}
        <UpdateBadge />
      </div>
    </footer>
  );
}

/** How many of the changed files you have marked viewed, and the way to the next that isn't. */
function Viewed() {
  const viewed = useService(IViewedService);
  const total = useStore((s) => s.files.length);
  const done = useStore((s) => listedOf(s).viewed);
  const changed = useStore((s) => listedOf(s).changed);
  if (!total) return <span className={statusItem("text-ink-3 hover:bg-transparent")}>No changes</span>;
  const said = (
    <span>
      {count(done)} of {count(total)} viewed
    </span>
  );
  return (
    // Said aloud as it changes.
    <span aria-live="polite" aria-atomic="true" className="flex shrink-0 items-center">
      {done === total ? (
        <span className={statusItem("text-ink-2 hover:bg-transparent")}>{said}</span>
      ) : (
        <Tooltip label="Open the next file you haven't viewed" action="next-unviewed" side="top">
          <button type="button" onClick={() => viewed.openNextUnviewed()} className={statusItem()}>
            {said}
          </button>
        </Tooltip>
      )}
      {changed ? (
        <Tooltip label="Changed since you marked them viewed. Open the next one" side="top">
          <button type="button" onClick={() => viewed.openNextChanged()} className={statusItem("text-orange-ink")}>
            {count(changed)} changed since
          </button>
        </Tooltip>
      ) : null}
    </span>
  );
}

/** The line you are on, or how many you selected; a click goes to another by its number. */
function Position() {
  const review = useService(IReviewService);
  const said = useStore((s) => {
    if (s.browse) return `Line ${s.browse.line}`;
    const at = review.getSelection(s);
    if (!at) return "";
    const lines = at.end - at.start + 1;
    return lines > 1 ? `${count(lines)} lines selected` : `${at.side === "deletions" ? "Old line" : "Line"} ${at.end}`;
  });
  if (!said) return null;
  return (
    <Tooltip label="Go to line" side="top">
      <button
        type="button"
        onClick={() => setState({ palette: "line" })}
        className={`${statusItem()} @max-lg/status:hidden`}
      >
        {said}
      </button>
    </Tooltip>
  );
}

/** What AI is doing now, in the words of the job; a click shows it. */
function Running() {
  const kind = useStore((s) =>
    s.job?.state === "running" ? s.job.kind : s.agent?.state === "running" ? "apply" : null,
  );
  if (!kind) return null;
  return (
    <button type="button" onClick={() => showPane("ai")} className={statusItem()}>
      <Spinner className="size-3" />
      {JOB[kind] ?? "AI is applying your comments"}
    </button>
  );
}

/** Your coding agent, where a review has no pull request to submit to. */
function Agent() {
  // Nor before GitHub has answered: it would go away again where there is a pull request.
  const isHidden = useStore((s) => !s.github || onPullRequest(s) || isAiBusy(s));
  return isHidden ? null : <AgentDesk />;
}

function Intel() {
  const path = useStore((s) => s.browse?.path ?? currentFileOf(s)?.name);
  return path ? <IntelStatus path={path} /> : null;
}

/** A commit shown in its popover, and the words in the bar it points at. */
type Shown = { sha: string; anchor: PopoverAnchor };

/**
 * Who last changed the line the cursor is on, when, and in which commit; a click shows that commit.
 * The popover is held here, not by the line: a click in it moves the cursor off the line, and must
 * not take the popover away before the click lands.
 */
export function LineHistory() {
  const path = useStore((s) => currentFileOf(s)?.name);
  // The old side's lines are gone: the change that took them is the review itself.
  // Before you move it, the cursor isn't drawn, and a line nobody can see has nothing to say.
  const line = useStore((s) =>
    s.browse || s.cursor === s.quietCursor || s.cursor?.side !== "additions" ? undefined : s.cursor.line,
  );
  const [shown, setShown] = useState<Shown | null>(null);
  return (
    <>
      {path && line ? <OfLine path={path} line={line} onShow={setShown} /> : null}
      {shown ? <CommitPopover sha={shown.sha} anchor={shown.anchor} onClose={() => setShown(null)} /> : null}
    </>
  );
}

function OfLine({ path, line, onShow }: { path: string; line: number; onShow: (shown: Shown) => void }) {
  const rev = useStore((s) => s.rev);
  const blame = useQuery(blameQuery(rev, path)).data;
  const at = blame?.lines[line - 1];
  if (!blame || at === undefined) return null;
  if (at === null)
    return <span className={statusItem("text-ink-3 hover:bg-transparent")}>Line {line} isn't committed yet</span>;
  const commit = blame.commits[at];
  if (!commit) return null;
  const { sha, author, subject, at: when } = commit;
  return (
    <Tooltip label={`Line ${line}: the commit that last changed it`} side="top">
      <button
        type="button"
        data-about-cursor=""
        onClick={(e) => {
          const r = e.currentTarget.getBoundingClientRect();
          onShow({ sha, anchor: { left: r.left, top: r.top, bottom: r.bottom, right: r.right } });
        }}
        className={`${statusItem("text-ink-3 hover:text-ink")} shrink`}
      >
        <GitCommit width={14} height={14} className="shrink-0" />
        <span className="shrink-0">
          {author}, {ago(when)}
        </span>
        <span className="min-w-0 max-w-96 truncate">{subject}</span>
      </button>
    </Tooltip>
  );
}
