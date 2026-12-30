import { useEffect, useState } from "react";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { IGitHubService } from "~/modules/pull-request/github-service";
import { fileAt } from "~/modules/review/patch-files";
import { IReviewService } from "~/modules/review/review-service";
import { ago, msOf } from "~/shared/lib/date";
import { noop } from "~/shared/lib/lifecycle";
import type { Thread, ThreadComment } from "~/shared/server/github";
import { useService } from "~/shared/state/service";
import { getState, setState, threadOf, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { ChatBubble, CheckCircle, OpenNewWindow, Undo } from "~/ui/icons";
import { Message, MessageCard, MessageFoot, MessageLine, MessageSlot } from "~/ui/Message";
import { Chip } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { IDraftsService } from "../drafts-service";
import { gist } from "../review";
import { DraftView } from "./Composer";

function Avatar({ c, size = 20 }: { c: ThreadComment; size?: number }) {
  const [broken, setBroken] = useState(false);
  return c.avatar && !broken ? (
    <img
      src={c.avatar}
      alt=""
      width={size}
      height={size}
      onError={() => setBroken(true)}
      style={{ width: size, height: size }}
      className="shrink-0 self-start rounded-full bg-hover object-cover ring ring-line"
    />
  ) : (
    <span
      style={{ width: size, height: size }}
      className="flex shrink-0 items-center justify-center self-start rounded-full bg-selected text-micro font-medium text-ink-2 uppercase"
    >
      {c.author.slice(0, 1)}
    </span>
  );
}

/**
 * The lines a thread's ```suggestion replaces, read from the file as GitHub does, so it shows as
 * a diff. Only for a current thread on new-side lines (where GitHub allows suggestions); an
 * outdated thread's lines have moved on, so its suggestion shows on its own.
 */
function useSuggestionBase(thread: Thread) {
  const review = useService(IReviewService);
  const [base, setBase] = useState<{ of: string; lines: string[] } | null>(null);
  const wants =
    !thread.outdated &&
    thread.subject === "line" &&
    thread.line !== null &&
    thread.side === "additions" &&
    thread.comments.some((c) => c.body.includes("```suggestion"));
  const from = thread.startLine ?? thread.line ?? 0;
  const to = thread.line ?? 0;
  const { path } = thread;
  // Kept with the place it was read from, so another thread's lines are never drawn for this one.
  const of = `${path}:${from}-${to}`;
  useEffect(() => {
    const file = wants ? fileAt(getState().files, path) : undefined;
    if (!file) return;
    let alive = true;
    review
      .getFileContents(file)
      .then((c) => alive && c.new !== null && setBase({ of, lines: c.new.split("\n").slice(from - 1, to) }), noop);
    return () => {
      alive = false;
    };
  }, [wants, of, path, from, to, review.getFileContents]);
  return wants && base?.of === of ? base.lines : null;
}

/** A comment that arrived while the review was open, until its thread is looked at. */
const NewDot = () => (
  <Tooltip label="New since you opened the review">
    <span role="img" aria-label="new" className="size-1.5 shrink-0 rounded-full bg-accent" />
  </Tooltip>
);

function Comment({ c, suggestionBase, fresh }: { c: ThreadComment; suggestionBase: string[] | null; fresh: boolean }) {
  return (
    <Message
      mark={<Avatar c={c} />}
      name={c.author}
      time={
        <a href={c.url} target="_blank" rel="noreferrer noopener" className="hover:text-ink-2">
          {ago(msOf(c.createdAt))}
        </a>
      }
      chip={fresh ? <NewDot /> : undefined}
    >
      <Markdown source={c.body} suggestionBase={suggestionBase} />
    </Message>
  );
}

/** A review thread already on the pull request, shown under its line. */
export function ThreadAnnotation({ id }: { id: string }) {
  const thread = useStore((s) => threadOf(s, id));
  return thread ? <ReviewThread thread={thread} /> : null;
}

/** Your replies in a thread that aren't posted, and whether you are at one of them or writing it. */
function useReplies(id: string) {
  const ids = useStore((s) =>
    s.drafts
      .filter((d) => d.replyTo === id)
      .map((d) => d.id)
      .join(","),
  );
  const isAt = useStore((s) => s.drafts.some((d) => d.replyTo === id && (d.id === s.editing || d.id === s.focused)));
  const isWriting = useStore((s) => s.drafts.some((d) => d.replyTo === id && d.id === s.editing));
  return { ids: ids ? ids.split(",") : [], isAt, isWriting };
}

function ReviewThread({ thread }: { thread: Thread }) {
  const gitHub = useService(IGitHubService);
  const replies = useReplies(thread.id);
  const focused = useStore((s) => s.focused === thread.id);
  const fresh = useStore((s) => s.freshComments);
  const [open, setOpen] = useState<boolean | null>(null);
  // Reaching the thread by keys or a click is looking at it: its new comments stop being new.
  useEffect(() => {
    if (focused) gitHub.markThreadSeen(thread.id);
  }, [focused, thread.id, gitHub]);
  const suggestionBase = useSuggestionBase(thread);
  // A reply you are writing, or went to, is never folded away with a resolved thread.
  const expanded = replies.isAt || (open ?? !thread.resolved);
  const first = thread.comments[0];
  if (!expanded)
    return (
      <MessageSlot>
        <MessageLine
          mark={<CheckCircle className="text-green" />}
          label="Resolved"
          text={first ? `${first.author}: ${gist(first.body)}` : undefined}
          onClick={() => setOpen(true)}
          trailing={
            <span className="flex shrink-0 items-center gap-2 text-ink-3 tabular-nums">
              {thread.comments.some((c) => fresh.has(c.id)) ? <NewDot /> : null}
              {thread.comments.length}
            </span>
          }
        />
      </MessageSlot>
    );
  return (
    <MessageSlot>
      <MessageCard
        aria-label={`Review thread by ${first?.author ?? "someone"}`}
        focused={focused || replies.isWriting}
        onClick={() => setState({ focused: thread.id })}
      >
        {thread.comments.map((c) => (
          <Comment key={c.id} c={c} suggestionBase={suggestionBase} fresh={fresh.has(c.id)} />
        ))}
        {/* Your replies, not yet posted, are the thread's next messages: no card inside the card. */}
        {replies.ids.map((id) => (
          <DraftView key={id} id={id} bare />
        ))}
        {/* While you write a reply the composer's own foot is the card's. */}
        {replies.isWriting ? null : (
          <ThreadActions thread={thread} {...(thread.resolved ? { onCollapse: () => setOpen(false) } : {})} />
        )}
      </MessageCard>
    </MessageSlot>
  );
}

function ThreadActions({ thread, onCollapse }: { thread: Thread; onCollapse?: () => void }) {
  const draftsService = useService(IDraftsService);
  const gitHub = useService(IGitHubService);
  const url = thread.comments[0]?.url;
  return (
    <MessageFoot>
      <Tooltip label="Reply: comment now, or add it to your review" action="reply">
        <Button tone="ghost" size="sm" onClick={() => draftsService.startReply(thread.id)}>
          <ChatBubble width={14} height={14} /> Reply
        </Button>
      </Tooltip>
      <Tooltip label={thread.resolved ? "Reopen" : "Resolve"} action="resolve">
        <Button tone="ghost" size="sm" onClick={() => gitHub.setThreadResolved(thread.id, !thread.resolved)}>
          {thread.resolved ? <Undo width={14} height={14} /> : <CheckCircle width={14} height={14} />}
          {thread.resolved ? "Reopen" : "Resolve"}
        </Button>
      </Tooltip>
      {thread.outdated ? <Chip>Outdated</Chip> : null}
      <span className="ml-auto flex items-center gap-1">
        {onCollapse ? (
          <Button tone="ghost" size="sm" onClick={onCollapse}>
            Collapse
          </Button>
        ) : null}
        {url ? (
          <a
            href={url}
            target="_blank"
            rel="noreferrer noopener"
            className="flex h-6 items-center gap-1.5 rounded-control px-2 text-caption text-ink-3 hover:bg-hover hover:text-ink"
          >
            <OpenNewWindow width={14} height={14} /> GitHub
          </a>
        ) : null}
      </span>
    </MessageFoot>
  );
}
