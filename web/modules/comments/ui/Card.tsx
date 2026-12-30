import { type ReactNode, useEffect, useRef, useState } from "react";
import { IJobService } from "~/modules/ai/job-service";
import { Note } from "~/modules/ai/ui/agent-parts";
import { toggleTask } from "~/modules/markdown/markdown-edit";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { isCommentPosting, isPosting } from "~/modules/pull-request/review-post-machine";
import { canPostNow, IReviewPostService, onPullRequest } from "~/modules/pull-request/review-post-service";
import { INavigationService } from "~/modules/review/navigation-service";
import { disposableTimeout } from "~/shared/lib/async";
import { ago } from "~/shared/lib/date";
import type { DismissReason, Draft, Proposal } from "~/shared/server/wire";
import { openPluginSettings } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { type NotPosted as Reason, setState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { CheckCircle, EditPencil, InfoCircle, Send, Sparks, Trash, WarningCircle } from "~/ui/icons";
import { Mark, Message, MessageCard, MessageLine, ReplyFrame } from "~/ui/Message";
import { Chip } from "~/ui/marks";
import { SuggestionDiff } from "~/ui/SuggestionDiff";
import { Tooltip } from "~/ui/Tooltip";
import { placeOf } from "../drafts";
import { IDraftsService } from "../drafts-service";
import { splitLabel } from "../review";
import { AgentOutcome, AgentThread } from "./AgentThread";
import { Confidence, hasFacts, ProposalFacts } from "./ProposalFacts";

export const LABEL_TONE: Record<string, string> = {
  blocking: "text-red-ink inset-ring inset-ring-red/45",
  issue: "text-red-ink inset-ring inset-ring-red/45",
  question: "text-accent-ink inset-ring inset-ring-accent/45",
  suggestion: "text-green-ink inset-ring inset-ring-green/45",
  praise: "text-green-ink inset-ring inset-ring-green/45",
  nit: "bg-selected text-ink-2",
  thought: "bg-selected text-ink-2",
};

export const where = (d: Draft) => (d.replyTo ? "Reply" : placeOf(d));

/** How long the cards around one that was gone to take to find their heights. */
const SETTLES_MS = 80;

/**
 * Brings a card into view by scrolling up or down only. scrollIntoView also slides a diff with
 * long lines sideways to fit the card, which cuts the start of every line of code.
 */
function revealVertically(el: HTMLElement) {
  const kept: [Element, number][] = [];
  let node: Node | null = el;
  while (node) {
    if (node instanceof Element && node.scrollWidth > node.clientWidth) kept.push([node, node.scrollLeft]);
    // Up through the slot the diff draws it in, and out of its shadow root.
    node =
      (node instanceof Element && node.assignedSlot) ||
      node.parentNode ||
      (node instanceof ShadowRoot ? node.host : null);
  }
  el.scrollIntoView({ block: "nearest" });
  for (const [scroller, left] of kept) scroller.scrollLeft = left;
}

/** A card you go to comes into view, and again each time you go to it. */
function useRevealed(id: string, focused: boolean) {
  const ref = useRef<HTMLElement>(null);
  const shown = useStore((s) => (s.shown?.id === id ? s.shown : null));
  // biome-ignore lint/correctness/useExhaustiveDependencies: gone to again, it comes up again
  useEffect(() => {
    if (!focused || !ref.current) return;
    revealVertically(ref.current);
    // A thread unfolding around it takes its room a frame or two later.
    const settled = disposableTimeout(() => ref.current && revealVertically(ref.current), SETTLES_MS);
    return () => settled.dispose();
  }, [focused, shown]);
  return ref;
}

/** Whether it is posted yet, and the lines it is on when there is more than one. A finding says only its lines. */
function useStanding(draft: Draft) {
  const onPr = useOnPullRequest();
  const sending = useStore((s) => isCommentPosting(s, draft.id));
  const lines = draft.replyTo || draft.start === draft.end ? null : where(draft);
  if (draft.proposal) return lines;
  const place = draft.start === 0 && !draft.replyTo ? "File" : lines;
  return [sending ? "Posting…" : onPr ? "Pending" : "Draft", place].filter(Boolean).join(" · ");
}

export function Card({ draft, focused, bare = false }: { draft: Draft; focused: boolean; bare?: boolean }) {
  const draftsService = useService(IDraftsService);
  const ref = useRevealed(draft.id, focused);
  const state = useStanding(draft);
  const refused = useStore((s) => s.post.refused[draft.id]);
  const proposal = draft.proposal ?? null;
  if (proposal?.dismissed) return <DismissedFinding draft={draft} proposal={proposal} />;
  const frame = {
    ref,
    focused,
    onClick: () => setState({ focused: draft.id }),
    onDoubleClick: () => draftsService.editDraft(draft.id),
  };
  const notPosted = refused ? <NotPosted id={draft.id} reason={refused} /> : null;
  const message = proposal ? (
    <Finding draft={draft} proposal={proposal} state={state}>
      {notPosted}
    </Finding>
  ) : (
    <Message
      mark={Mark.you}
      name="You"
      state={state}
      time={ago(draft.updatedAt)}
      actions={<DraftActions draft={draft} />}
    >
      <Said draft={draft} />
      <AgentOutcome id={draft.id} />
      {notPosted}
    </Message>
  );
  return bare ? (
    <ReplyFrame {...frame}>{message}</ReplyFrame>
  ) : (
    <MessageCard {...frame} accent={!!proposal}>
      {message}
      {proposal || draft.replyTo ? null : <AgentThread draft={draft} />}
    </MessageCard>
  );
}

/** What the comment says, and the change it suggests. */
function Said({ draft }: { draft: Draft }) {
  const draftsService = useService(IDraftsService);
  const navigation = useService(INavigationService);
  const { label, rest } = splitLabel(draft.body);
  const openPlace = (path: string, line: number) => navigation.openLocation({ path, line });
  return (
    <>
      {rest.trim() || label ? (
        <div>
          {/* The comment's kind opens its first line, as it does where it is written. */}
          {label ? (
            <span
              className={`float-left mt-0.5 mr-1.5 flex h-5 items-center rounded-chip px-1.5 text-micro font-medium ${LABEL_TONE[label]}`}
            >
              {label}
            </span>
          ) : null}
          <Markdown
            source={rest}
            suggestionBase={draft.anchor}
            onToggleTask={(i) => draftsService.updateDraft(draft.id, { body: toggleTask(draft.body, i) })}
            onPlace={openPlace}
          />
        </div>
      ) : null}
      {draft.suggestion !== null ? <SuggestionDiff before={draft.anchor} after={draft.suggestion.split("\n")} /> : null}
    </>
  );
}

/** What you can do with a comment of yours that isn't posted. */
function DraftActions({ draft }: { draft: Draft }) {
  const draftsService = useService(IDraftsService);
  const post = useService(IReviewPostService);
  const canPostNow = useCanPostNow();
  // One post at a time: while the review or another comment is on its way, this one waits.
  const posting = useStore(isPosting);
  return (
    <span className="flex items-center gap-0.5 [&_button:not(:hover)]:text-ink-3">
      {draft.suggestion !== null ? (
        <IconButton
          label="Apply suggestion"
          action="apply-suggestion"
          size="sm"
          onClick={() => draftsService.applySuggestion(draft.id)}
        >
          <CheckCircle />
        </IconButton>
      ) : null}
      {canPostNow ? (
        <IconButton
          label={posting ? "Another post is on its way" : "Comment now, on its own"}
          action="comment-now"
          size="sm"
          disabled={posting}
          explained
          onClick={() => post.commentNow(draft.id)}
        >
          <Send />
        </IconButton>
      ) : null}
      <IconButton label="Edit" action="edit-comment" size="sm" onClick={() => draftsService.editDraft(draft.id)}>
        <EditPencil />
      </IconButton>
      <IconButton
        label="Delete"
        action="delete-comment"
        tone="danger"
        size="sm"
        onClick={() => draftsService.removeDraft(draft.id)}
      >
        <Trash />
      </IconButton>
    </span>
  );
}

/** What a co-review found: AI's words, how sure it is, and your answer. */
function Finding({
  draft,
  proposal,
  state,
  children,
}: {
  draft: Draft;
  proposal: Proposal;
  state: string | null;
  children: ReactNode;
}) {
  const draftsService = useService(IDraftsService);
  const jobs = useService(IJobService);
  // What a finding rests on is there to check one you doubt, not to read every time.
  const [why, setWhy] = useState(false);
  return (
    // When a finding was made is left out: the co-review's own line has it.
    <Message
      mark={Mark.ai}
      name="AI"
      state={state}
      chip={proposal.severity === "important" ? <Chip tone="red">Important</Chip> : undefined}
      actions={
        // A finding's answers are always in reach: a yes, a no, and making it yours to change.
        <span className="flex items-center gap-0.5">
          {hasFacts(proposal, draft.body) ? (
            <IconButton
              label={why ? "Hide what it rests on" : "When it fails, and what AI read"}
              size="sm"
              aria-expanded={why}
              onClick={() => setWhy((w) => !w)}
            >
              <InfoCircle />
            </IconButton>
          ) : null}
          <IconButton
            label="Edit: changed, it becomes your comment"
            action="edit-comment"
            size="sm"
            onClick={() => draftsService.editDraft(draft.id)}
          >
            <EditPencil />
          </IconButton>
        </span>
      }
    >
      <Said draft={draft} />
      {why ? <ProposalFacts proposal={proposal} said={draft.body} /> : null}
      {/* How sure, then the answer, the yes last. */}
      <div className="mt-3 flex items-center gap-1.5">
        <Confidence verdict={proposal.verdict} />
        <span className="flex-1" />
        <Tooltip label="Dismiss: it stays here, folded" action="delete-comment">
          <Button tone="ghost" size="sm" onClick={() => draftsService.dismissFinding(draft.id)}>
            Dismiss
          </Button>
        </Tooltip>
        <Tooltip label="Accept: it becomes your comment" action="accept-proposal">
          <Button tone="secondary" size="sm" onClick={() => jobs.accept(draft.id)}>
            Accept
          </Button>
        </Tooltip>
      </div>
      {children}
    </Message>
  );
}

/**
 * A finding you dismissed: folded where it was, as a resolved thread is on GitHub. A click
 * reads it again, and Restore puts it back among the ones that wait.
 */
function DismissedFinding({ draft, proposal }: { draft: Draft; proposal: Proposal }) {
  const draftsService = useService(IDraftsService);
  const navigation = useService(INavigationService);
  const [open, setOpen] = useState(false);
  const { rest } = splitLabel(draft.body);
  const why = REASONS.find((r) => r.id === proposal.reason);
  return (
    <MessageLine
      mark={<Sparks />}
      label="Dismissed finding"
      text={<Note text={rest.trim().split("\n")[0] ?? ""} />}
      open={open}
      onToggle={() => setOpen((o) => !o)}
      trailing={
        <>
          {why ? (
            <Chip>{why.label}</Chip>
          ) : open ? null : (
            <Tooltip label="Say why, and co-review learns from it" side="top">
              <Button tone="ghost" size="sm" onClick={() => setOpen(true)}>
                Why?
              </Button>
            </Tooltip>
          )}
          <Button tone="ghost" size="sm" className="-mr-1" onClick={() => draftsService.restoreFinding(draft.id)}>
            Restore
          </Button>
        </>
      }
    >
      <WhyDismissed id={draft.id} reason={proposal.reason ?? null} />
      <Markdown
        source={rest}
        suggestionBase={draft.anchor}
        onPlace={(path, line) => navigation.openLocation({ path, line })}
      />
      {draft.suggestion !== null ? <SuggestionDiff before={draft.anchor} after={draft.suggestion.split("\n")} /> : null}
      <ProposalFacts proposal={proposal} said={draft.body} />
    </MessageLine>
  );
}

/** Why a finding was dismissed, as you can say it. Only Wrong says co-review was mistaken. */
const REASONS: { id: DismissReason; label: string; says: string }[] = [
  { id: "wrong", label: "Wrong", says: "It isn't so: co-review checks findings like it harder" },
  {
    id: "noise",
    label: "Not worth raising",
    says: "It may be so, but not worth a comment: co-review raises fewer like it",
  },
  { id: "handled", label: "Already handled", says: "It is so, and taken care of: co-review learns nothing from it" },
];

/** Why you dismissed it, to say or change: what co-review learns from. A second click takes it back. */
function WhyDismissed({ id, reason }: { id: string; reason: DismissReason | null }) {
  const draftsService = useService(IDraftsService);
  return (
    <div className="mb-2 flex flex-wrap items-center gap-1">
      <span className="mr-1 text-caption text-ink-3">Why</span>
      {REASONS.map((r) => (
        <Tooltip key={r.id} label={r.says} side="top">
          <Button
            tone={reason === r.id ? "secondary" : "ghost"}
            size="sm"
            aria-pressed={reason === r.id}
            onClick={() => draftsService.sayWhyDismissed(id, reason === r.id ? null : r.id)}
          >
            {r.label}
          </Button>
        </Tooltip>
      ))}
    </div>
  );
}

export function NotPosted({ id, reason }: { id: string; reason: Reason }) {
  const post = useService(IReviewPostService);
  // A sign-in is offered only where one is missing; anything else (GitHub not answering, a line
  // it won't take) is tried again.
  const signedOut = useStore((s) => s.github?.status === "unavailable" && !!s.github.signedOut);
  const posting = useStore(isPosting);
  return (
    <div className="mt-2 flex items-start gap-2 rounded-control bg-red-tint px-2.5 py-2 text-body">
      <WarningCircle width={14} height={14} className="mt-0.5 shrink-0 text-red-ink" />
      <span className="min-w-0 flex-1 leading-snug text-ink-2">
        <span className="font-medium text-ink">{reason.said}</span> {reason.why}
      </span>
      {signedOut ? (
        <Button tone="ghost" size="sm" className="-my-0.5" onClick={() => openPluginSettings("github")}>
          Sign in
        </Button>
      ) : (
        <Tooltip
          label={
            posting
              ? "Another post is on its way"
              : reason.fetch
                ? "nit fetches the pull request's newest commit, then posts this comment at its line there"
                : "It stays pending, and posts with your review too"
          }
          side="top"
        >
          <Button
            tone="ghost"
            size="sm"
            className="-my-0.5"
            disabled={posting}
            explained
            onClick={() => post.commentNow(id)}
          >
            {reason.fetch ? "Fetch and try again" : "Retry"}
          </Button>
        </Tooltip>
      )}
    </div>
  );
}

export const useOnPullRequest = () => useStore(onPullRequest);

export const useCanPostNow = () => useStore(canPostNow);
