import { useQuery } from "@tanstack/react-query";
import { type RefObject, useRef, useState } from "react";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { INavigationService } from "~/modules/review/navigation-service";
import { scheduleAtNextFrame } from "~/shared/lib/async";
import { basename, counted, roundFrom } from "~/shared/lib/words";
import { pageReview } from "~/shared/server/api";
import { aiRunsQuery, repoAiNowQuery } from "~/shared/server/query";
import type { AiRuns, AskThread, Job, Prefs } from "~/shared/server/wire";
import { openSettings } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { type State, setState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { OneAsk } from "~/ui/EmptyState";
import { useFocusOnceDrawn } from "~/ui/focus";
import { ArrowUp, Page, ReturnArrow, Sparks, Trash, Xmark } from "~/ui/icons";
import { Mark, MessageLine, MessageSlot } from "~/ui/Message";
import { Pixels, Shimmer } from "~/ui/marks";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { IAgentService } from "../agent-service";
import { IJobService } from "../job-service";
import { StopButton } from "./agent-parts";

const STARTERS = [
  "What could go wrong here?",
  "Explain this change",
  "Who relies on this?",
  "Does this follow the project's guidelines?",
];

const TOOL_VERB: Record<string, string> = {
  Read: "Reading",
  Grep: "Searching for",
  Glob: "Looking for",
  grep: "Searching for",
  multi_grep: "Searching for",
  find_files: "Looking for",
  read_file: "Reading",
  read_guideline: "Reading the guideline",
  file_diff: "Reading the diff of",
  read: "Reading",
  diff: "Reading the diff of",
  symbol: "Looking up",
  search: "Searching for",
  impact: "Weighing what it can break",
  checks: "Reading CI",
  source: "Reading the dependency's source",
  guideline: "Reading the guideline",
};

const linesOf = (a: { start: number; end: number }) =>
  a.start === a.end ? `line ${a.start}` : `lines ${a.start}–${a.end}`;

/** The files an answer read, as chips that open them: "Read 4 files  a.ts  b.rs  +2". */
function Sources({ reads }: { reads: string[] }) {
  const navigation = useService(INavigationService);
  const shown = reads.slice(0, 3);
  return (
    <div className="mt-2 flex min-w-0 flex-wrap items-center gap-1 text-caption text-ink-3">
      <span className="mr-0.5">Read {counted(reads.length, "file")}</span>
      {shown.map((r) => {
        const [, path = r, line] = /^(.*?)(?::(\d+))?(?:-\d+)?$/.exec(r) ?? [];
        return (
          <button
            key={r}
            type="button"
            title={r}
            onClick={() => navigation.openLocation({ path, line: Number(line ?? 1) })}
            className="flex h-5 items-center gap-1 rounded-chip bg-selected px-1.5 font-mono text-micro text-ink-2 hover:text-ink"
          >
            <Page width={12} height={12} className="text-ink-3" />
            {basename(path)}
          </button>
        );
      })}
      {reads.length > shown.length ? <span>+{reads.length - shown.length}</span> : null}
    </div>
  );
}

/** One question and its answer. */
function Turn({ question, answer, streaming = false }: { question: string; answer: string; streaming?: boolean }) {
  return (
    <div className="py-2 first:pt-0 [&+&]:shadow-hairline-t">
      <p className="mb-1.5 text-body text-ink-3">{question}</p>
      {answer ? (
        <div className="text-body">
          <Markdown source={answer} streaming={streaming} />
        </div>
      ) : null}
    </div>
  );
}

type At = NonNullable<State["asking"]>;

const openAiSettings = () => openSettings("ai");

const isOn = (job: Job, { path, side, start, end }: At) =>
  job.at?.path === path && job.at.side === side && job.at.start === start && job.at.end === end;

/** What was said about these lines: the saved turns, and the one being asked now. */
function useConversation(at: At) {
  const jobs = useService(IJobService);
  const job = useStore((s) => s.job);
  // A conversation reopened from the list (maybe outdated), else the current one on these lines.
  const thread = useStore((s) => (at.thread ? s.asks.find((t) => t.id === at.thread) : jobs.findAskAt(at)));
  const here = job?.kind === "ask" && isOn(job, at) ? job : null;
  // Once saved, a finished answer is the thread's last turn; don't show it twice.
  const saved = thread?.turns.at(-1);
  const isSaved = here?.state === "done" && saved?.question === here.question && saved.answer === here.answer.trim();
  const live = isSaved ? null : here;
  return {
    thread,
    live,
    running: here?.state === "running",
    /** The answer a comment can be written from. */
    latest: live?.state === "done" ? live.answer : saved?.answer,
  };
}

/**
 * Ask Claude about the selected lines, right under them: the answer streams in, grounded in
 * the code it reads and the project's guidelines. The conversation is kept for the review, so
 * coming back to these lines shows it again, and a follow-up continues it. "Comment with this"
 * turns the latest answer into your draft.
 */
export function AskAnnotation() {
  const at = useStore((s) => s.asking);
  return at ? <AskHere at={at} /> : null;
}

function AskHere({ at }: { at: At }) {
  const jobs = useService(IJobService);
  const agentService = useService(IAgentService);
  const talk = useConversation(at);
  const { thread, live, running } = talk;
  const input = useRef<HTMLTextAreaElement>(null);
  // Nothing can run AI on this machine yet: the box says so before you ask, with the way to set it up.
  // The effective AI for this review, when a repository override sets it, else the default.
  const global = useQuery(aiRunsQuery).data;
  const here = useQuery(repoAiNowQuery(pageReview)).data?.effective;
  const ai = here ?? global;
  const noAi = ai?.runs === null ? ai.why : null;

  useFocusOnceDrawn(input);

  const where = linesOf(at);
  const send = (question: string) => {
    if (question.trim() && !running) void jobs.ask(question);
  };
  const close = () => {
    if (running) void agentService.stop();
    setState({ asking: null });
  };
  const talked = !!thread?.turns.length || !!live;

  return (
    <MessageSlot>
      <section aria-label={`Ask AI about ${where}`} className="border-y border-accent/45 bg-canvas">
        <AskHeader where={where} saved={running ? undefined : thread} onClose={close} />
        {talked ? <Conversation {...talk} canAsk={!noAi} onAsk={send} /> : null}
        {noAi ? (
          <div className="px-3 pt-0.5 pb-3">
            <OneAsk
              bare
              title="Set up AI to ask about this"
              action={
                <Button tone="primary" size="sm" onClick={openAiSettings}>
                  Set up AI
                </Button>
              }
              onLater={close}
            >
              {noAi}
            </OneAsk>
          </div>
        ) : (
          <AskBox input={input} where={where} ai={ai} talked={talked} running={running} onSend={send} onClose={close} />
        )}
      </section>
    </MessageSlot>
  );
}

/** `saved`: the conversation that can be deleted from here. */
function AskHeader({ where, saved, onClose }: { where: string; saved: AskThread | undefined; onClose: () => void }) {
  const jobs = useService(IJobService);
  return (
    <header className="flex h-9 items-center gap-2.5 pr-2 pl-3 text-caption">
      {Mark.ai}
      <span className="shrink-0 font-medium whitespace-nowrap text-ink">Ask AI</span>
      <span className="min-w-0 truncate whitespace-nowrap text-ink-3">{where}</span>
      <span className="ml-auto flex shrink-0 items-center gap-1">
        {saved ? (
          <IconButton
            label="Delete this conversation"
            onClick={() => {
              jobs.deleteAsk(saved.id);
              setState({ asking: null });
            }}
          >
            <Trash />
          </IconButton>
        ) : null}
        <Kbd k="Esc" quiet />
        <IconButton label="Close" keys="Esc" onClick={onClose}>
          <Xmark />
        </IconButton>
      </span>
    </header>
  );
}

/** Every turn so far, then what the answer came from and what can be done with it. */
function Conversation({
  thread,
  live,
  running,
  latest,
  canAsk,
  onAsk,
}: ReturnType<typeof useConversation> & { canAsk: boolean; onAsk: (question: string) => void }) {
  const answer = running ? undefined : latest;
  return (
    <div className="max-h-[60vh] scrolls px-3 pb-2.5">
      {thread?.outdated ? (
        <p className="mb-2 flex items-baseline gap-1.5 rounded-control bg-orange-tint px-2.5 py-1.5 text-caption">
          <span className="shrink-0 font-medium text-orange-ink">Outdated</span>
          <span className="text-pretty text-ink-2">
            These lines have changed. A follow-up starts a new conversation about them as they are now.
          </span>
        </p>
      ) : null}
      {thread?.turns.map((t) => (
        <Turn key={t.at} question={t.question} answer={t.answer} />
      ))}
      {live ? <Turn question={live.question ?? ""} answer={live.answer} streaming={running} /> : null}
      {running ? <Working /> : null}
      {live?.state === "failed" ? <Failed job={live} onAsk={onAsk} /> : null}
      {answer ? <AnswerActions answer={answer} job={live} /> : null}
      {answer && canAsk ? (
        <FollowUps asked={[...(thread?.turns ?? []), live].map((t) => t?.question)} onAsk={onAsk} />
      ) : null}
    </div>
  );
}

/** What Claude is doing right now, under the answer it's writing. */
function Working() {
  const tool = useStore((s) => s.agentActivity.findLast((a) => a.kind === "tool"));
  const target = tool?.kind === "tool" ? tool.target : null;
  return (
    <output className="flex h-6 min-w-0 items-center gap-2 text-caption">
      <Pixels />
      <Shimmer className="shrink-0 font-medium">
        {tool?.kind === "tool" ? (TOOL_VERB[tool.tool] ?? tool.tool) : "Thinking"}
      </Shimmer>
      {target ? (
        <span className="h-5 min-w-0 truncate rounded-chip bg-selected px-1.5 font-mono text-micro leading-5 text-ink-2">
          {target}
        </span>
      ) : null}
    </output>
  );
}

/** Why there is no answer, with the way out of it. */
function Failed({ job, onAsk }: { job: Job; onAsk: (question: string) => void }) {
  const { question, error, needs } = job;
  return (
    <p className="mt-1 text-body text-red">
      {error ?? "AI couldn't answer."}
      {needs === "codex-sign-in" || needs === "openai-key" ? (
        <span className="block text-ink-3">
          Run <code className="font-mono">codex login</code> in a terminal, or add an OpenAI key in{" "}
          <button type="button" className="text-accent-ink hover:underline" onClick={openAiSettings}>
            Settings → AI
          </button>
          .
        </span>
      ) : null}
      {/* The question left the box when it was sent: asking it again is one press, not retyping. */}
      {question ? (
        <Button tone="secondary" size="sm" className="mt-2 block" onClick={() => onAsk(question)}>
          Ask again
        </Button>
      ) : null}
    </p>
  );
}

/** Under an answer: the files it read and the guidelines it had, while they are known, and a comment made from it. */
function AnswerActions({ answer, job }: { answer: string; job: Job | null }) {
  const jobs = useService(IJobService);
  const activity = useStore((s) => s.agentActivity);
  const reads =
    job?.state === "done"
      ? activity.flatMap((a) =>
          a.kind === "tool" && /read|diff/i.test(a.tool) && a.target.includes(".") ? [a.target] : [],
        )
      : [];
  const guidelines = job?.guidelines.inline ?? [];
  return (
    <>
      {reads.length ? <Sources reads={[...new Set(reads)]} /> : null}
      <div className="mt-2 flex items-center gap-1.5">
        <Button tone="secondary" size="sm" onClick={() => jobs.commentFromAnswer(answer)}>
          Comment with this
        </Button>
        {guidelines.length ? (
          <span className="ml-auto truncate text-caption text-ink-3" title={guidelines.join("\n")}>
            Used {counted(guidelines.length, "project guideline")}
          </span>
        ) : null}
      </div>
    </>
  );
}

/** What's left to ask, of the questions nit offers. */
function FollowUps({ asked, onAsk }: { asked: (string | null | undefined)[]; onAsk: (question: string) => void }) {
  const left = STARTERS.filter((q) => !asked.includes(q)).slice(0, 2);
  if (!left.length) return null;
  return (
    <div className="mt-3">
      <p className="mb-1 text-caption text-ink-3">Follow-ups</p>
      {left.map((q) => (
        <button
          key={q}
          type="button"
          onClick={() => onAsk(q)}
          className="flex h-8 w-full items-center gap-2 rounded-control px-1 text-left text-body text-ink-2 not-last:shadow-hairline-b hover:text-ink"
        >
          <ReturnArrow width={14} height={14} className="shrink-0 text-ink-3" />
          <span className="min-w-0 truncate">{q}</span>
        </button>
      ))}
    </div>
  );
}

/**
 * The `@` and `/` completions at the caret: @ names a changed file, a leading / picks one of the
 * starter questions. `onKey` takes the keys that are theirs while they show, and says so.
 */
function useCompletions(text: string, caret: number, onPick: (option: string, at: NonNullable<Completing>) => void) {
  const files = useStore((s) => s.files);
  const [picked, setPicked] = useState(0);
  const [dismissedAt, setDismissedAt] = useState<number | null>(null);
  const completing = completingAt(text, caret);
  const optionsOf = ({ kind, query, from }: NonNullable<Completing>) => {
    if (from === dismissedAt) return [];
    return kind === "file"
      ? matching(
          files.map((f) => f.name),
          query,
        )
      : matching(STARTERS, query, STARTERS.length);
  };
  const options = completing ? optionsOf(completing) : [];
  const at = Math.min(picked, options.length - 1);
  const pick = (option: string) => {
    if (completing) onPick(option, completing);
  };
  const onKey = (e: React.KeyboardEvent): boolean => {
    if (!options.length) return false;
    const isTaken = e.key === "Tab" || (e.key === "Enter" && !e.nativeEvent.isComposing);
    if (e.key === "ArrowDown") setPicked(roundFrom(options.length, at, 1));
    else if (e.key === "ArrowUp") setPicked(roundFrom(options.length, at, -1));
    else if (isTaken) {
      const option = options[at];
      if (option === undefined) return false;
      pick(option);
    } else if (e.key === "Escape") {
      e.stopPropagation();
      setDismissedAt(completing?.from ?? null);
    } else return false;
    e.preventDefault();
    return true;
  };
  return { options, isFiles: completing?.kind === "file", at, setPicked, pick, onKey };
}

function Completions({ options, isFiles, at, setPicked, pick }: Omit<ReturnType<typeof useCompletions>, "onKey">) {
  return (
    <div role="listbox" aria-label={isFiles ? "Changed files" : "Questions"} className="p-1 shadow-hairline-b">
      {options.map((o, i) => (
        <div
          key={o}
          role="option"
          tabIndex={-1}
          aria-selected={i === at}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => pick(o)}
          onKeyDown={(e) => {
            if (e.key === "Enter") pick(o);
          }}
          onMouseMove={() => setPicked(i)}
          className="flex h-7 cursor-default items-center gap-2 rounded-control px-2 text-caption text-ink-2 aria-selected:bg-selected aria-selected:text-ink"
        >
          {isFiles ? (
            <>
              <Page width={14} height={14} className="shrink-0 text-ink-3" />
              <span className="shrink-0 font-medium">{basename(o)}</span>
              <span className="min-w-0 truncate font-mono text-ink-3 [direction:rtl]">{o}</span>
            </>
          ) : (
            <>
              <span className="font-mono text-ink-3">/</span>
              <span className="truncate">{o}</span>
            </>
          )}
        </div>
      ))}
    </div>
  );
}

/** Where the question is written, with the starter questions over it until something was asked. */
function AskBox({
  input,
  where,
  ai,
  talked,
  running,
  onSend,
  onClose,
}: {
  input: RefObject<HTMLTextAreaElement | null>;
  where: string;
  ai: AiRuns | undefined;
  talked: boolean;
  running: boolean;
  onSend: (question: string) => void;
  onClose: () => void;
}) {
  const [text, setText] = useState("");
  // Where the caret is, for the @ and / completions.
  const [caret, setCaret] = useState(0);
  const send = (question: string) => {
    if (!question.trim() || running) return;
    onSend(question);
    setText("");
  };
  const { onKey, ...completions } = useCompletions(text, caret, (option, { kind, from }) => {
    if (kind === "command") return send(option);
    const next = completed(text, caret, from, option);
    setText(next.text);
    setCaret(next.caret);
    scheduleAtNextFrame(() => input.current?.setSelectionRange(next.caret, next.caret));
  });
  const isCompleting = completions.options.length > 0;
  return (
    <>
      {talked || isCompleting ? null : (
        <div className="flex flex-wrap gap-1.5 px-3 pb-2.5">
          {STARTERS.map((q) => (
            <button
              key={q}
              type="button"
              onClick={() => send(q)}
              className="h-6 rounded-chip bg-hover px-2 text-caption text-ink-2 hover:bg-selected hover:text-ink"
            >
              {q}
            </button>
          ))}
        </div>
      )}
      <div className="bg-inset shadow-hairline-t">
        {isCompleting ? <Completions {...completions} /> : null}
        <div className="flex min-h-9 items-end gap-2 py-1 pr-2 pl-3">
          <textarea
            ref={input}
            value={text}
            rows={1}
            onChange={(e) => {
              setText(e.target.value);
              setCaret(e.target.selectionStart);
              completions.setPicked(0);
            }}
            onSelect={(e) => setCaret(e.currentTarget.selectionStart)}
            onKeyDown={(e) => {
              if (onKey(e)) return;
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) send(text);
              else if (e.key === "Escape") {
                e.stopPropagation();
                onClose();
              } else return;
              e.preventDefault();
            }}
            placeholder={talked ? "Ask a follow-up…" : `Ask about ${where}, or type @ or /`}
            aria-label="Question for AI"
            className="max-h-32 min-h-6 flex-1 resize-none bg-transparent text-body leading-6 text-ink outline-none placeholder:text-ink-3 [field-sizing:content]"
          />
          {running ? (
            <StopButton tone="ghost" size="sm" />
          ) : (
            <>
              <ModelButton ai={ai} />
              <IconButton label="Ask" keys="Enter" onClick={() => send(text)} disabled={!text.trim()}>
                <ArrowUp />
              </IconButton>
            </>
          )}
        </div>
      </div>
    </>
  );
}

/** Which AI answers, and the way to change it. */
function ModelButton({ ai }: { ai: AiRuns | undefined }) {
  const model = modelLabel(
    ai,
    useStore((s) => s.prefs),
  );
  if (!model) return null;
  return (
    <Tooltip label="Which AI answers: change it in Settings" side="top">
      <button
        type="button"
        onClick={openAiSettings}
        className="mb-0.5 flex h-6 max-w-32 shrink-0 items-center rounded-chip px-1.5 text-caption text-ink-3 hover:bg-hover hover:text-ink"
      >
        <span className="truncate">{model}</span>
      </button>
    </Tooltip>
  );
}

/**
 * Where you talked with Claude, folded to one quiet line under the lines: the last question and
 * how many. Opening it shows the whole conversation again.
 */
export function AskChip({ id }: { id: string }) {
  const t = useStore((s) => s.asks.find((x) => x.id === id));
  if (!t) return null;
  const last = t.turns.at(-1);
  return (
    <MessageSlot>
      <MessageLine
        mark={<Sparks className="text-accent-ink" />}
        label="Asked AI"
        text={last?.question}
        onClick={() => setState({ asking: { path: t.path, side: t.side, start: t.start, end: t.end }, peek: null })}
        trailing={
          t.turns.length > 1 ? (
            <span className="shrink-0 text-ink-3 tabular-nums">+{t.turns.length - 1}</span>
          ) : undefined
        }
      />
    </MessageSlot>
  );
}

/** What the composer is completing at the caret: a changed file after `@`, or a question after a leading `/`. */
export type Completing = { kind: "file" | "command"; query: string; from: number } | null;

/** The `@` or leading `/` word that ends at the caret, if the caret is at one. */
export function completingAt(text: string, caret: number): Completing {
  const before = text.slice(0, caret);
  const command = /^\/(\S*)$/.exec(before);
  if (command) return { kind: "command", query: command[1] ?? "", from: 0 };
  const file = /(?:^|\s)@(\S*)$/.exec(before);
  if (file) {
    const query = file[1] ?? "";
    return { kind: "file", query, from: caret - query.length - 1 };
  }
  return null;
}

/** Up to `max` of `options` that hold the query, case ignored; those starting with it first. */
export function matching(options: string[], query: string, max = 6): string[] {
  const q = query.toLowerCase();
  const hits = options.filter((o) => o.toLowerCase().includes(q));
  const starts = (o: string) => o.toLowerCase().split("/").at(-1)?.startsWith(q) ?? false;
  return [...hits.filter(starts), ...hits.filter((o) => !starts(o))].slice(0, max);
}

/** `text` with the word being completed (from `from` to the caret) put back as `pick` and a space. */
export function completed(text: string, caret: number, from: number, pick: string) {
  const next = `${text.slice(0, from)}${pick} ${text.slice(caret)}`;
  return { text: next, caret: from + pick.length + 1 };
}

/** Which model answers, in a few words, or null when no AI is set up. */
function modelLabel(ai: AiRuns | undefined, p: Prefs): string | null {
  switch (ai?.runs) {
    case "claude":
      return p.model === "default" ? "Claude" : `Claude ${p.model}`;
    case "codex":
      return p.codexModel ? `Codex ${p.codexModel}` : "Codex";
    case "acp":
      return [p.acpAgent || "Agent", p.acpModel].filter(Boolean).join(" ");
    case "nit":
      return p.nitModel || (ai.chosen.key === "anthropic" || !ai.provider ? "Claude Opus" : ai.provider);
    default:
      return null;
  }
}
