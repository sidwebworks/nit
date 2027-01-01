import { type ReactNode, useState } from "react";
import { isWaiting } from "~/modules/comments/drafts";
import { IDraftsService } from "~/modules/comments/drafts-service";
import { titleOf } from "~/modules/comments/review";
import { type ChangedFile, changedFiles } from "~/modules/files/change-parts";
import { Breakdown } from "~/modules/files/ui/Breakdown";
import { INavigationService } from "~/modules/review/navigation-service";
import { ago } from "~/shared/lib/date";
import { basename, counted } from "~/shared/lib/words";
import type { AgentOutcome, AgentRun, CoReview, Job } from "~/shared/server/wire";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { type AgentActivity, getState, isAiBusy, setState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import {
  ChatBubble,
  CheckCircle,
  Copy,
  EditPencil,
  Eye,
  MinusCircle,
  NavArrowDown,
  Page,
  Search,
  Sparks,
  Terminal,
  Undo,
  WarningTriangle,
} from "~/ui/icons";
import { Elapsed, Pixels, Shimmer } from "~/ui/marks";
import { SidePanelBody } from "~/ui/SidePanel";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { IAgentService } from "../agent-service";
import { coReviewMarkdown } from "../co-review";
import { IJobService } from "../job-service";
import { Note, OUTCOME, StopButton } from "./agent-parts";
import { CoReviewButton } from "./CoReviewButton";
import { CoReviewCard, headline, LensChip, readLine } from "./CoReviewCard";
import { RunsWith } from "./RunsWith";

/** What came of a comment, as the Comments list marks it: a check, a dash, a speech bubble. */
const OUTCOME_ICON: Record<AgentOutcome["status"], ReactNode> = {
  done: <CheckCircle width={14} height={14} className="text-green" />,
  skipped: <MinusCircle width={14} height={14} className="text-ink-3" />,
  question: <ChatBubble width={14} height={14} className="text-accent-ink" />,
};

/** A step's verb and icon, whichever agent took it: Claude Code says `Read`, nit's own agent `read`. */
function toolOf(tool: string): { verb: string; icon: ReactNode } {
  switch (tool.toLowerCase()) {
    case "read":
      return { verb: "Read", icon: <Page /> };
    case "grep":
    case "glob":
    case "search":
      return { verb: "Search", icon: <Search /> };
    case "edit":
      return { verb: "Edit", icon: <EditPencil /> };
    case "write":
      return { verb: "Write", icon: <EditPencil /> };
    case "bash":
      return { verb: "Run", icon: <Terminal /> };
    default:
      return { verb: tool.charAt(0).toUpperCase() + tool.slice(1), icon: <Page /> };
  }
}

/** A step's target as its chip shows it: a file by its name and lines, anything else (a search, a command) whole. */
function chipOf(verb: string, target: string) {
  if (verb !== "Read" && verb !== "Edit" && verb !== "Write") return target;
  const [, path = target, lines = ""] = /^(.*?)(:\d+(?:-\d+)?)?$/.exec(target) ?? [];
  return `${basename(path)}${lines}`;
}

/** The steps shown before "N earlier": enough to follow along, not a log to scroll. */
const RECENT_STEPS = 8;

/** "9s", "1m 14s": how long a run took. */
const took = (ms: number) => {
  const s = Math.max(1, Math.round(ms / 1000));
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${s % 60}s`;
};

/**
 * What the agent did: a step a row, its verb and what it took it on, and what it said between
 * them. The step under way shimmers. Folds to its count.
 */
function Steps({
  activity,
  running,
  span,
}: {
  activity: AgentActivity[];
  running: boolean;
  /** When the run the steps are of started and ended. */
  span: { since: number; until: number | null } | null;
}) {
  // Open while it works; a finished run's steps are a click away under what came of it.
  const [open, setOpen] = useState(running);
  // Folded the moment the run ends, as it is when the panel opens on a finished one.
  const [wasRunning, setWasRunning] = useState(running);
  if (wasRunning !== running) {
    setWasRunning(running);
    setOpen(running);
  }
  const [all, setAll] = useState(false);
  const earlier = all ? 0 : Math.max(0, activity.length - RECENT_STEPS);
  const tools = activity.filter((a) => a.kind === "tool").length;
  const notes = activity.length - tools;
  const label = [tools ? `${counted(tools, "step")}` : "", notes ? `${counted(notes, "note")}` : ""]
    .filter(Boolean)
    .join(", ");
  return (
    <section className="mb-3">
      {/* How long it worked, folded over the steps it took. */}
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="mx-1 flex h-7 items-center gap-1.5 rounded-control px-1.5 text-caption text-ink-3 hover:bg-hover hover:text-ink-2"
      >
        <Sparks width={14} height={14} />
        {running ? (
          <Shimmer className="font-medium">Working</Shimmer>
        ) : span?.until ? (
          <span className="font-medium text-ink-2">Worked for {took(span.until - span.since)}</span>
        ) : null}
        <span>{label}</span>
        <NavArrowDown
          width={12}
          height={12}
          className={`transition-transform duration-150 ease-in-out ${open ? "rotate-180" : ""}`}
        />
      </button>
      {open ? (
        <ol className="mt-0.5 ml-4 border-l border-line">
          {earlier ? (
            <li>
              <button
                type="button"
                onClick={() => setAll(true)}
                className="ml-4 flex h-6 items-center rounded-control px-1.5 text-caption text-ink-3 hover:bg-hover hover:text-ink-2"
              >
                {earlier} earlier
              </button>
            </li>
          ) : null}
          {activity.slice(earlier).map((a, j) => {
            const i = earlier + j;
            const now = running && i === activity.length - 1;
            if (a.kind === "text")
              return (
                <li key={i} className="flex gap-2 px-2 py-1">
                  <span className="flex h-5 w-4 shrink-0 items-center justify-center text-ink-3">
                    <Sparks width={14} height={14} />
                  </span>
                  <p className="line-clamp-3 min-w-0 text-caption leading-5 text-ink-2">
                    <Note text={a.text} />
                  </p>
                </li>
              );
            const { verb, icon } = toolOf(a.tool);
            return (
              <li key={i} className="flex h-7 min-w-0 items-center gap-2 px-2" title={a.target || undefined}>
                <span className="flex w-4 shrink-0 items-center justify-center text-ink-3 [&_svg]:size-3.5">
                  {icon}
                </span>
                <span className="shrink-0 text-caption font-medium text-ink">
                  {now ? <Shimmer>{verb}</Shimmer> : verb}
                </span>
                {a.target ? (
                  <span className="h-5 min-w-0 truncate rounded-chip bg-selected px-1.5 font-mono text-micro leading-5 text-ink-2">
                    {chipOf(verb, a.target)}
                  </span>
                ) : null}
              </li>
            );
          })}
        </ol>
      ) : null}
    </section>
  );
}

const seconds = (run: AgentRun) => Math.max(1, Math.round(((run.endedAt ?? Date.now()) - run.startedAt) / 1000));

/** One line under the title: what's happening, or what happened. */
function summary(run: AgentRun) {
  const n = run.drafts.length;
  if (run.state === "running") return `Applying ${counted(n, "comment")}…`;
  if (run.state === "failed") return run.error ? `Couldn't finish: ${run.error}` : "Couldn't finish.";
  if (run.state === "undone") return "Undone";
  const done = run.outcomes.filter((o) => o.status === "done").length;
  const parts = [
    run.state === "stopped" ? "Stopped" : `Applied ${done} of ${n}`,
    `${counted(run.files.length, "file")}`,
    `${seconds(run)}s`,
    run.costUsd ? `$${run.costUsd.toFixed(2)}` : null,
  ];
  return parts.filter(Boolean).join(" · ");
}

function Section({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="mb-2">
      <div className="flex min-h-9 items-center gap-2 px-2">
        <h3 className="min-w-0 flex-1 text-caption font-medium text-ink-3">{title}</h3>
        {action}
      </div>
      {children}
    </section>
  );
}

/** A running co-review in a line: its reviewers (each part of a large change, from each angle), and the files read so far. */
function reviewProgress(job: Job): string {
  const p = job.progress;
  if (!p) return "Reading the diff…";
  const read = `${p.read} of ${p.files} files read`;
  return p.parts > 1 ? `${p.done} of ${p.parts} reviewers done · ${read}…` : `Reading the diff · ${read}…`;
}

/**
 * The co-review: while it runs, that it does; after, its card (what it read, what it let go,
 * what it couldn't check). The file list's foot comes here once no finding waits.
 */
function CoReviewSummary({ job, report }: { job: Job | null; report: CoReview | null }) {
  return (
    <Section title="Co-review">
      {job?.state === "running" ? (
        <Reviewing job={job} />
      ) : (
        <>
          {/* The last one ended without a report of its own: said above the report before it, if any. */}
          {job?.state === "failed" || job?.state === "stopped" ? <Ended job={job} /> : null}
          {report ? <Report report={report} /> : null}
        </>
      )}
    </Section>
  );
}

function Reviewing({ job }: { job: Job }) {
  const { progress } = job;
  return (
    <>
      <output className="flex h-7 items-center gap-2 px-2" aria-label={reviewProgress(job)}>
        <Pixels />
        <Shimmer className="text-body font-medium">{progress ? "Reviewing" : "Reading the diff"}</Shimmer>
        <span className="flex-1" />
        <Elapsed since={job.startedAt} className="text-caption text-ink-3" />
      </output>
      {progress?.files ? (
        <div
          role="progressbar"
          aria-label="Files read"
          aria-valuemin={0}
          aria-valuemax={progress.files}
          aria-valuenow={progress.read}
          className="mt-1 mb-2"
        >
          <ReadMap seen={progress.seen ?? []} now={progress.seen?.at(-1)}>
            {`${progress.read} of ${progress.files} files read${
              progress.parts > 1 ? ` · ${progress.done} of ${progress.parts} reviewers done` : ""
            }`}
          </ReadMap>
        </div>
      ) : null}
    </>
  );
}

/** One that failed, or that you stopped. */
function Ended({ job }: { job: Job }) {
  const isFailed = job.state === "failed";
  return (
    <div className="px-2 pb-3">
      <p className="flex min-h-7 items-center gap-2 text-body font-medium text-ink">
        {isFailed ? (
          <WarningTriangle width={16} height={16} className="shrink-0 text-red" />
        ) : (
          <MinusCircle width={16} height={16} className="shrink-0 text-ink-3" />
        )}
        {isFailed ? "It didn't finish" : "You stopped it"}
        <span className="flex-1" />
        <span className="text-caption font-normal text-ink-3 tabular-nums">
          {ago(job.startedAt)}
          {job.endedAt ? ` · ${took(job.endedAt - job.startedAt)}` : ""}
        </span>
      </p>
      {isFailed ? (
        <p className="pl-6 text-body text-pretty text-ink-2">{job.error ?? "It ended before its report."}</p>
      ) : null}
    </div>
  );
}

function Report({ report }: { report: CoReview }) {
  const waiting = useStore((s) => s.drafts.filter(isWaiting).length);
  const clipboard = useService(IClipboardService);
  const copy = () =>
    clipboard.copy(
      coReviewMarkdown(
        report,
        getState().drafts.filter((d) => d.proposal),
      ),
      "the co-review",
    );
  return (
    <>
      <p className="flex items-center gap-2 px-2 pb-1 text-body font-medium leading-snug text-ink">
        <span className="min-w-0 flex-1">{headline(report, waiting)}</span>
        <LensChip report={report} />
        <IconButton label="Copy as Markdown" size="sm" onClick={copy}>
          <Copy />
        </IconButton>
      </p>
      <ReadMap seen={report.covered.map((c) => c.path)} notes={new Map(report.covered.map((c) => [c.path, c.note]))}>
        {readLine(report)}
      </ReadMap>
      <CoReviewCard report={report} />
    </>
  );
}

/**
 * The plan while Apply with AI works: each comment it was given is a step, and the
 * card counts the time. What came of each shows under Comments once it ends.
 */
function ApplyPlan({ run }: { run: AgentRun }) {
  const drafts = useStore((s) => s.drafts);
  const n = run.drafts.length;
  return (
    <div className="mb-2 px-2">
      <output className="flex h-7 items-center gap-2">
        <Pixels />
        <Shimmer className="text-body font-medium">Applying {n === 1 ? "one comment" : `${n} comments`}</Shimmer>
        <span className="flex-1" />
        <Elapsed since={run.startedAt} className="text-caption text-ink-3" />
      </output>
      <ol>
        {run.drafts.map((id) => {
          const d = drafts.find((x) => x.id === id);
          return (
            <li key={id} className="flex h-7 min-w-0 items-center gap-2.5 text-caption">
              <span className="flex w-4 shrink-0 justify-center" aria-hidden>
                <span className="size-1.5 rounded-full bg-line-strong" />
              </span>
              <span className="min-w-0 flex-1 truncate text-ink-2">{d ? titleOf(d.body) : "A resolved comment"}</span>
              {d ? (
                <span className="shrink-0 font-mono text-ink-3">
                  {basename(d.path)}
                  {d.start ? `:${d.start}` : ""}
                </span>
              ) : null}
            </li>
          );
        })}
      </ol>
    </div>
  );
}

const ABILITIES = [
  {
    icon: <Sparks />,
    name: "Co-review",
    what: "Reads the whole change and proposes comments. You choose which to keep.",
  },
  { icon: <ChatBubble />, name: "Ask", action: "ask", what: "Answers questions about the lines you're on." },
  { icon: <EditPencil />, name: "Apply", what: "Makes the changes your comments ask for. Start it from Comments." },
];

/** What AI can do in a review where it has done nothing yet. */
function CanDo() {
  return (
    <ul className="flex flex-col gap-4 px-2 pt-3">
      {ABILITIES.map((a) => (
        <li key={a.name} className="grid grid-cols-[16px_1fr] gap-x-2.5">
          <span className="flex h-5 items-center text-ink-3 [&_svg]:size-4">{a.icon}</span>
          <span className="flex h-5 items-center gap-2 text-body font-medium text-ink">
            {a.name}
            {a.action ? <Kbd action={a.action} quiet /> : null}
          </span>
          <span className="col-start-2 mt-0.5 text-caption text-pretty text-ink-2">{a.what}</span>
        </li>
      ))}
    </ul>
  );
}

/** What AI did in this review: its co-review, your questions, the comments it applied. */
export function AgentPane() {
  const run = useStore((s) => s.agent);
  const activity = useStore((s) => s.agentActivity);
  const job = useStore((s) => s.job);
  const report = useStore((s) => s.data?.coreview ?? null);
  const hasAsks = useStore((s) => s.asks.length > 0);
  const review = job?.kind === "review" ? job : null;
  const isApplying = run?.state === "running";
  const isUnused = !report && !run && !job && !hasAsks && !activity.length;
  return (
    <>
      {run && !isApplying ? (
        <p className="flex h-9 shrink-0 items-center truncate px-3 text-caption text-ink-3 tabular-nums shadow-hairline-b">
          {summary(run)}
        </p>
      ) : null}
      <SidePanelBody className="px-1.5 py-1">
        {isApplying ? (
          <Section title="Apply with AI">
            <ApplyPlan run={run} />
          </Section>
        ) : null}
        {report || review ? <CoReviewSummary job={review} report={report} /> : null}
        {isUnused ? <CanDo /> : null}
        <Questions />
        {run ? <RunResult run={run} /> : null}
        {activity.length ? (
          <Steps activity={activity} running={isApplying || job?.state === "running"} span={spanOf(run, job)} />
        ) : null}
      </SidePanelBody>
      <AgentFoot run={run} job={job} />
    </>
  );
}

/** When the work under way (or the last of it) started and ended: applying comments, or a job, whichever came later. */
function spanOf(run: AgentRun | null, job: Job | null) {
  const last = run && (!job || run.startedAt >= job.startedAt) ? run : job;
  return last ? { since: last.startedAt, until: last.endedAt } : null;
}

/** What you asked about lines of the change: a click opens the conversation where it is. */
function Questions() {
  const jobs = useService(IJobService);
  const asks = useStore((s) => s.asks);
  if (!asks.length) return null;
  return (
    <Section title="Questions">
      {asks.map((t) => (
        <button
          key={t.id}
          type="button"
          onClick={() => jobs.reopen(t)}
          className="flex w-full min-w-0 flex-col gap-0.5 rounded-control px-2 py-1.5 text-left hover:wash-hover"
        >
          <span className="truncate text-body text-ink">{t.turns.at(-1)?.question}</span>
          <span className="truncate font-mono text-caption text-ink-3">
            {t.path}:{t.start === t.end ? t.start : `${t.start}-${t.end}`}
            {t.turns.length > 1 ? ` · ${t.turns.length} questions` : ""}
            {t.outdated ? " · lines changed" : ""}
          </span>
        </button>
      ))}
    </Section>
  );
}

/** What came of each comment it was given, and the files it changed. */
function RunResult({ run }: { run: AgentRun }) {
  return (
    <>
      {run.state !== "running" && run.outcomes.length ? (
        <Section title="Comments">
          {run.outcomes.map((o) => (
            <OutcomeRow key={o.id} outcome={o} />
          ))}
        </Section>
      ) : null}
      {run.files.length ? (
        <Section title="Files changed">
          {/* One chip a file, its change in a letter. */}
          <div className="flex flex-wrap gap-1.5 px-2 pb-1">
            {run.files.map((f) => (
              <Tooltip key={f.path} label={f.path} side="top">
                <span className="flex h-6 max-w-full items-center gap-1.5 rounded-chip bg-field px-2 font-mono text-caption text-ink-2">
                  <span className="truncate">{basename(f.path)}</span>
                  <span
                    className={`font-medium ${
                      f.status === "A" ? "text-green" : f.status === "D" ? "text-red" : "text-orange"
                    }`}
                  >
                    {f.status}
                  </span>
                </span>
              </Tooltip>
            ))}
          </div>
        </Section>
      ) : null}
    </>
  );
}

function OutcomeRow({ outcome: o }: { outcome: AgentOutcome }) {
  const draftsService = useService(IDraftsService);
  const d = useStore((s) => s.drafts.find((x) => x.id === o.id));
  return (
    <button
      type="button"
      disabled={!d}
      onClick={() => {
        setState({ view: "review" });
        if (d) draftsService.focusDraft(d.id);
      }}
      className="flex w-full items-start gap-2.5 rounded-control px-2 py-1.5 text-left enabled:hover:bg-hover"
    >
      <span className="flex h-5 w-4 shrink-0 items-center justify-center" title={OUTCOME[o.status].label}>
        {OUTCOME_ICON[o.status]}
        <span className="sr-only">{OUTCOME[o.status].label}: </span>
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-body leading-5 text-ink">
          <Note text={o.note} />
        </span>
        <span className="block truncate font-mono text-caption text-ink-3">
          {d ? `${basename(d.path)}${d.start ? `:${d.start}` : ""}` : "resolved"}
        </span>
      </span>
    </button>
  );
}

/** What AI may do while it works, and stopping it; then undoing or reading its changes, or asking for a co-review. */
function AgentFoot({ run, job }: { run: AgentRun | null; job: Job | null }) {
  const agentService = useService(IAgentService);
  const isReviewing = job?.kind === "review" && job.state === "running";
  const isRunning = isAiBusy({ agent: run, job });
  return (
    <footer className="flex h-9 shrink-0 items-center gap-2 pr-2 pl-3 shadow-hairline-t">
      <span className="min-w-0 flex-1 truncate text-caption text-ink-3">
        {isReviewing ? (
          "Reads only. No commands."
        ) : isRunning ? (
          "Edits files here. Runs no commands."
        ) : run?.files.length && run.state !== "undone" ? null : (
          <RunsWith />
        )}
      </span>
      {isRunning ? (
        <StopButton tone="secondary" size="sm" />
      ) : run?.files.length && run.state !== "undone" ? (
        <>
          <Button tone="ghost" size="sm" onClick={() => agentService.undo()}>
            <Undo width={14} height={14} /> Undo
          </Button>
          <Button tone="primary" size="sm" onClick={agentService.showChanges}>
            <Eye width={14} height={14} /> Show changes
          </Button>
        </>
      ) : (
        <CoReviewButton />
      )}
    </footer>
  );
}

/**
 * What AI read of the change, part by part: each bar fills as its files are read, so what it
 * never looked at stays dark. `now` is the file it is on. A click opens the file.
 */
function ReadMap({
  seen,
  now,
  notes,
  children,
}: {
  seen: string[];
  now?: string | undefined;
  /** What it said of each file, once it has. */
  notes?: ReadonlyMap<string, string>;
  /** How much was read, said under the bars until you point at a file. */
  children: string;
}) {
  const [at, setAt] = useState<ChangedFile | null>(null);
  const files = useStore((s) => s.files);
  const categories = useStore((s) => s.categories);
  const viewed = useStore((s) => s.viewed);
  const navigation = useService(INavigationService);
  const read = new Set(seen);
  // Comments are the review's own list's to tell.
  const all = changedFiles({ files, categories, viewed, github: null, drafts: [] }, undefined);
  return (
    <div className="px-2 pb-1.5">
      <Breakdown
        files={all}
        telling={{
          fill: (f) => (f.path === now ? "now" : read.has(f.path) ? "seen" : "unseen"),
          isDone: (f) => read.has(f.path),
          done: "Read",
          words: (f) => [read.has(f.path) ? "read by AI" : "not read by AI"],
        }}
        onPoint={setAt}
        onOpen={(f) => navigation.openPath(f.path)}
      />
      <p className="mt-1 flex h-5 items-center gap-2 text-caption text-ink-3 tabular-nums">
        {at ? (
          <>
            <span className="max-w-3/5 shrink-0 truncate text-ink-2">{basename(at.path)}</span>
            <span className="min-w-0 truncate">{read.has(at.path) ? (notes?.get(at.path) ?? "Read") : "Not read"}</span>
          </>
        ) : (
          children
        )}
      </p>
    </div>
  );
}
