import type { ReactNode } from "react";
import { barOf, isReplyKey, newsPaths } from "~/modules/ai/agent-news";
import { IAgentService } from "~/modules/ai/agent-service";
import { basename, counted } from "~/shared/lib/words";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, ButtonKey, IconButton } from "~/ui/Button";
import { Refresh, Xmark } from "~/ui/icons";
import { Shimmer } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { changeText } from "../live";
import { IReviewService } from "../review-service";

/**
 * The code changed underneath the review: a strip across the window under the title bar says so,
 * what changed on the left and what to do at its right end. It pushes the panes down rather than
 * covering any of them, and in focus mode it is the window's top edge.
 *
 * Nothing is swapped in while you read, with one exception: what your coding agent changed for a
 * comment comes in with its answer, or the answer would sit over the code it says it fixed. That
 * waits too while you are writing. A refresh keeps drafts and viewed marks.
 */
export function StaleBar() {
  const bar = useStore(barOf);
  const unreachable = useStore((s) => s.unreachable);
  // A refresh needs nit: while it isn't answering, there is none to offer.
  if (unreachable) return null;
  if (bar === "stale") return <OutOfDate />;
  if (bar === "working") return <AgentWorking />;
  if (bar === "waiting") return <AgentWaits />;
  if (bar === "changed") return <AgentChanged />;
  return null;
}

/** The strip: what changed, then its actions at the right end. */
const Bar = ({ children, actions }: { children: ReactNode; actions: ReactNode }) => (
  <output className="flex h-8 shrink-0 items-center gap-3 bg-surface pr-1.5 pl-3 whitespace-nowrap shadow-hairline-b">
    <span className="flex min-w-0 flex-1 items-center gap-2 text-body">{children}</span>
    <span className="flex shrink-0 items-center gap-1">{actions}</span>
  </output>
);

const Agent = () => <span aria-hidden className="mx-1 size-2 shrink-0 rotate-45 bg-accent" />;

function OutOfDate() {
  const review = useService(IReviewService);
  const stale = useStore((s) => s.stale);
  if (!stale) return null;
  return (
    <Bar
      actions={
        <Button tone="wait" size="sm" onClick={() => review.refreshFromCode()}>
          <Refresh width={14} height={14} />
          Refresh <ButtonKey tone="wait" action="reload" />
        </Button>
      }
    >
      <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-orange" />
      <span className="shrink-0 font-medium text-ink">Out of date</span>
      <span className="min-w-0 truncate text-ink-2">{changeText(stale)}</span>
    </Bar>
  );
}

/** Your agent is changing the code: only said. Pressed, what it has so far comes in, so one that stopped leaves nothing stuck. */
function AgentWorking() {
  const review = useService(IReviewService);
  const files = useStore((s) => s.stale?.agent);
  if (!files?.length) return null;
  return (
    <Bar
      actions={
        <Tooltip label="Comes in when it answers. See what it has so far now.">
          <Button
            tone="ghost"
            size="sm"
            aria-label="Your agent is editing. See it now."
            onClick={() => void review.refreshFromCode()}
          >
            See it now
          </Button>
        </Tooltip>
      }
    >
      <Agent />
      <Shimmer className="min-w-0 truncate text-ink-2">
        Agent editing {files.length === 1 ? basename(files[0] ?? "") : `${files.length} files`}
      </Shimmer>
    </Bar>
  );
}

function AgentChangedFiles() {
  const count = useStore((s) => newsPaths(s).length);
  return (
    <>
      <Agent />
      <span className="text-ink-2">Agent changed</span>
      <span className="-ml-0.5 font-medium text-ink tabular-nums">{counted(count, "file")}</span>
    </>
  );
}

/** Your agent answered while you write: the code stays still under you until you send or cancel. */
function AgentWaits() {
  const agent = useService(IAgentService);
  return (
    <Bar
      actions={
        <Tooltip label="Comes in when you're done writing. Update now if you'd rather see it first.">
          <Button tone="ghost" size="sm" onClick={() => agent.bringIn()}>
            Update
          </Button>
        </Tooltip>
      }
    >
      <AgentChangedFiles />
    </Bar>
  );
}

function AgentChanged() {
  const agent = useService(IAgentService);
  // With a thread in focus R replies to it.
  const taken = useStore(isReplyKey);
  return (
    <Bar
      actions={
        <>
          <Button tone="ghost" size="sm" onClick={() => agent.showAnswers()}>
            Show {taken ? null : <ButtonKey action="agent-news" />}
          </Button>
          <IconButton label="Dismiss" size="sm" onClick={() => agent.dismissNews()}>
            <Xmark />
          </IconButton>
        </>
      }
    >
      <AgentChangedFiles />
    </Bar>
  );
}
