import { barOf, isReplyKey, newsPaths } from "~/modules/ai/agent-news";
import { IAgentService } from "~/modules/ai/agent-service";
import { basename, counted } from "~/shared/lib/words";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, ButtonKey, IconButton } from "~/ui/Button";
import { Refresh, Xmark } from "~/ui/icons";
import { Shimmer } from "~/ui/marks";
import { StandingCard, StandingPlace } from "~/ui/StandingCard";
import { changeText } from "../live";
import { IReviewService } from "../review-service";

/**
 * The code changed underneath the review: a card where the toasts are says what changed and what to
 * do about it. It stays until you do that, so only your agent's finished changes have a ×.
 *
 * Nothing is swapped in while you read, with one exception: what your coding agent changed for a
 * comment comes in with its answer, or the answer would sit over the code it says it fixed. That
 * waits too while you are writing. A refresh keeps drafts and viewed marks.
 */
export function StaleToast() {
  const bar = useStore(barOf);
  // A refresh needs nit: while it isn't answering, there is none to offer, and its own card is here.
  const unreachable = useStore((s) => s.unreachable);
  return <StandingPlace>{unreachable || !bar ? null : CARDS[bar]}</StandingPlace>;
}

const agentMark = <span aria-hidden className="size-2 rotate-45 bg-accent" />;

function OutOfDate() {
  const review = useService(IReviewService);
  const stale = useStore((s) => s.stale);
  if (!stale) return null;
  return (
    <StandingCard
      mark={<span aria-hidden className="size-1.5 rounded-full bg-orange" />}
      title="Out of date"
      about={changeText(stale)}
      action={
        <Button tone="wait" size="sm" onClick={() => review.refreshFromCode()}>
          <Refresh width={14} height={14} />
          Refresh <ButtonKey tone="wait" action="reload" />
        </Button>
      }
    />
  );
}

/** Your agent is changing the code: only said. Pressed, what it has so far comes in, so one that stopped leaves nothing stuck. */
function AgentWorking() {
  const review = useService(IReviewService);
  const files = useStore((s) => s.stale?.agent);
  if (!files?.length) return null;
  return (
    <StandingCard
      mark={agentMark}
      title={
        <Shimmer className="truncate">
          Agent editing {files.length === 1 ? basename(files[0] ?? "") : `${files.length} files`}
        </Shimmer>
      }
      about="Comes in when it answers."
      action={
        <Button
          tone="ghost"
          size="sm"
          aria-label="Your agent is editing. See it now."
          onClick={() => void review.refreshFromCode()}
        >
          See it now
        </Button>
      }
    />
  );
}

function AgentChangedFiles() {
  const count = useStore((s) => newsPaths(s).length);
  return <span className="tabular-nums">Agent changed {counted(count, "file")}</span>;
}

/** Your agent answered while you write: the code stays still under you until you send or cancel. */
function AgentWaits() {
  const agent = useService(IAgentService);
  return (
    <StandingCard
      mark={agentMark}
      title={<AgentChangedFiles />}
      about="Comes in when you're done writing."
      action={
        <Button tone="ghost" size="sm" onClick={() => agent.bringIn()}>
          Update now
        </Button>
      }
    />
  );
}

function AgentChanged() {
  const agent = useService(IAgentService);
  // With a thread in focus R replies to it.
  const taken = useStore(isReplyKey);
  return (
    <StandingCard
      mark={agentMark}
      title={<AgentChangedFiles />}
      action={
        <>
          <Button tone="ghost" size="sm" onClick={() => agent.showAnswers()}>
            Show {taken ? null : <ButtonKey action="agent-news" />}
          </Button>
          <IconButton label="Dismiss" size="sm" onClick={() => agent.dismissNews()}>
            <Xmark />
          </IconButton>
        </>
      }
    />
  );
}

/** One thing at a time (`barOf`). */
const CARDS = {
  stale: <OutOfDate />,
  working: <AgentWorking />,
  waiting: <AgentWaits />,
  changed: <AgentChanged />,
};
