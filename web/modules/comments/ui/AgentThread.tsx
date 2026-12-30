import { useLayoutEffect, useRef, useState } from "react";
import { IAgentService } from "~/modules/ai/agent-service";
import { Note, OutcomeChip } from "~/modules/ai/ui/agent-parts";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { ago } from "~/shared/lib/date";
import { basename } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import type { Draft, Reply } from "~/shared/server/wire";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button, ButtonKey } from "~/ui/Button";
import { ChatBubble, CheckCircle, Page } from "~/ui/icons";
import { Mark, Message, MessageFoot } from "~/ui/Message";
import { Chip, Disclosure, Waiting } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { useWork } from "~/ui/use-work";
import { IDraftsService } from "../drafts-service";
import { earlierOf, gist } from "../review";

/**
 * Your coding agent's side of a comment (`nit mcp`'s comments and reply): its answers and yours,
 * as the thread's next messages, then what to do with it. Resolved, the comment goes.
 */
export function AgentThread({ draft }: { draft: Draft }) {
  const draftsService = useService(IDraftsService);
  const working = useStore((s) => s.desk.working.includes(draft.id));
  const listening = useStore((s) => s.desk.listening);
  const answering = useStore((s) => s.answering === draft.id);
  const [open, setOpen] = useState(false);
  const replies = draft.replies ?? [];
  if (!replies.length && !working) return null;
  const earlier = earlierOf(replies);
  const answered = replies.at(-1)?.from === "agent";
  return (
    <>
      {earlier.length ? <Earlier replies={earlier} open={open} onToggle={() => setOpen((o) => !o)} /> : null}
      {replies.map((r, at) =>
        at < earlier.length && !open ? null : (
          // biome-ignore lint/suspicious/noArrayIndexKey: replies are only added to, never moved
          <AgentReply key={at} id={draft.id} reply={r} at={at} />
        ),
      )}
      {working ? (
        <div className="flex h-10 items-center gap-2.5 px-3 text-caption">
          {Mark.ai}
          <span className="font-medium text-ink">Agent</span>
          <Waiting className="text-ink-3">Working on it</Waiting>
        </div>
      ) : null}
      {answering ? (
        <AnswerBox id={draft.id} />
      ) : (
        // Resolve is here even mid-work: an agent that stopped never leaves a comment stuck.
        <MessageFoot>
          <Tooltip label="Resolve: the comment goes" action="resolve-agent">
            <Button tone="ghost" size="sm" onClick={() => draftsService.removeDraft(draft.id, true)}>
              <CheckCircle width={14} height={14} /> Resolve
            </Button>
          </Tooltip>
          {answered ? (
            <Tooltip label="Reply: it goes back to your agent" action="reply-agent">
              <Button tone="ghost" size="sm" onClick={() => setState({ answering: draft.id, focused: draft.id })}>
                <ChatBubble width={14} height={14} /> Reply
              </Button>
            </Tooltip>
          ) : null}
          {listening || !replies.length ? null : (
            <Tooltip label="Your agent sees this when it next asks nit for comments">
              <span className="ml-auto px-1.5 text-caption text-ink-3">Agent not listening</span>
            </Tooltip>
          )}
        </MessageFoot>
      )}
    </>
  );
}

/** The messages between your comment and the last exchange, folded: one line, with your agent's latest answer in them. */
function Earlier({ replies, open, onToggle }: { replies: Reply[]; open: boolean; onToggle: () => void }) {
  const latest = replies.findLast((r) => r.from === "agent") ?? replies[replies.length - 1];
  return (
    <button
      type="button"
      aria-expanded={open}
      onClick={(e) => {
        e.stopPropagation(); // the card in focus scrolls to fit: opened, you read on from this line
        onToggle();
      }}
      className="flex h-8 w-full items-center gap-2.5 px-3 text-left text-caption text-ink-3 hover:bg-hover hover:text-ink-2"
    >
      <span className="flex size-5 shrink-0 items-center justify-center">
        <Disclosure open={open} />
      </span>
      <span className="shrink-0 font-medium text-ink-2 tabular-nums">{replies.length} earlier</span>
      {open || !latest ? null : <span className="min-w-0 truncate">{gist(latest.body)}</span>}
    </button>
  );
}

function AgentReply({ id, reply, at }: { id: string; reply: Reply; at: number }) {
  const agentService = useService(IAgentService);
  const files = reply.files ?? [];
  const agent = reply.from === "agent";
  const shown = files.slice(0, 2).map((f) => basename(f.path));
  return (
    <Message
      mark={agent ? Mark.ai : Mark.you}
      name={agent ? "Agent" : "You"}
      time={ago(reply.at)}
      chip={agent && files.length ? <Chip tone="green">Changed</Chip> : undefined}
    >
      <Markdown source={reply.body} />
      {agent && files.length && reply.after ? (
        <button
          type="button"
          onClick={() => agentService.showAnswers([{ id, at }])}
          className="mt-2 flex h-7 max-w-full items-center gap-1.5 rounded-control bg-inset px-2 text-caption text-ink-2 hover:bg-hover hover:text-ink"
        >
          <Page width={14} height={14} className="shrink-0 text-ink-3" />
          <span className="min-w-0 truncate font-mono">
            {shown.join(", ")}
            {files.length > shown.length ? ` +${files.length - shown.length}` : ""}
          </span>
          <span className="shrink-0 text-ink-3">· Show what changed</span>
        </button>
      ) : null}
    </Message>
  );
}

/** What Claude did with this comment on its last pass, and a way to clear the comment. */
export function AgentOutcome({ id }: { id: string }) {
  const draftsService = useService(IDraftsService);
  const outcome = useStore((s) =>
    s.agent && s.agent.state !== "undone" && s.agent.state !== "running"
      ? s.agent.outcomes.find((o) => o.id === id)
      : undefined,
  );
  if (!outcome) return null;
  return (
    <div className="mt-2 flex items-start gap-2 rounded-control bg-inset px-2.5 py-2 text-body">
      <OutcomeChip status={outcome.status} />
      <span className="min-w-0 flex-1 leading-snug text-ink-2">
        <Note text={outcome.note} />
      </span>
      <Button tone="ghost" size="sm" className="-my-0.5" onClick={() => draftsService.removeDraft(id)}>
        Resolve
      </Button>
    </div>
  );
}

/** Your answer to your agent, in the comment's foot: ⌘Enter sends it, Esc puts it away. */
function AnswerBox({ id }: { id: string }) {
  const draftsService = useService(IDraftsService);
  const [text, setText] = useState("");
  const { isWorking: sending, error, start } = useWork();
  const ref = useRef<HTMLTextAreaElement>(null);
  useAutoGrow(ref, text);
  const close = () => setState({ answering: null });
  // Sent, the box closes; not, it keeps your words and says why.
  const send = () => {
    if (text.trim()) start(() => draftsService.answerAgent(id, text));
  };
  return (
    <div className="shadow-hairline-t">
      <textarea
        ref={ref}
        // biome-ignore lint/a11y/noAutofocus: opened by Reply, to write in
        autoFocus
        value={text}
        rows={2}
        aria-label="Reply to your agent"
        placeholder="Reply to your agent"
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key === "Escape") close();
          if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) send();
        }}
        className="block w-full resize-none bg-transparent px-3 pt-2.5 text-body text-ink outline-none placeholder:text-ink-3"
      />
      <div className="flex min-h-9 items-center gap-1 px-2 py-1">
        {error ? (
          <span className="min-w-0 truncate px-1 text-caption text-red-ink">Didn't send: {reasonOf(error)}</span>
        ) : null}
        <span className="ml-auto flex items-center gap-1">
          <Button tone="ghost" size="sm" onClick={close}>
            Cancel <ButtonKey k="Esc" />
          </Button>
          <Button tone="primary" size="sm" disabled={!text.trim() || sending} onClick={() => send()}>
            Send <ButtonKey tone="primary" k="Mod+Enter" />
          </Button>
        </span>
      </div>
    </div>
  );
}

/** The box grows with its text in CSS (field-sizing); this measures it only where the browser has no field-sizing. */
export function useAutoGrow(ref: React.RefObject<HTMLTextAreaElement | null>, value: string) {
  // biome-ignore lint/correctness/useExhaustiveDependencies: re-measures whenever the text changes
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || CSS.supports("field-sizing", "content")) return;
    el.style.height = "0px";
    el.style.height = `${el.scrollHeight}px`;
  }, [ref, value]);
}
