import { Effect } from "effect";
import { isWaiting, orderFindings } from "~/modules/comments/drafts";
import type { IDraftsService } from "~/modules/comments/drafts-service";
import { type INavigationService, NO_PANEL } from "~/modules/review/navigation-service";
import { currentFileOf, type IReviewService, type LineRange } from "~/modules/review/review-service";
import { noop } from "~/shared/lib/lifecycle";
import { counted, roundFrom } from "~/shared/lib/words";
import type { api as Api, NotStarted } from "~/shared/server/api";
import type { AskThread, Draft, Job, JobKind, Lens, LiveEvent } from "~/shared/server/wire";
import { isFilesPanelShown } from "~/shared/services/layout-service";
import type { INotificationService } from "~/shared/services/notification-service";
import type { IPreferencesService } from "~/shared/services/preferences-service";
import { atPlugin, atSettings, paneShown } from "~/shared/sheets";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import type { State } from "~/shared/state/state";
import type { ILicenseService } from "./license-service";
import { sayAiNotStarted } from "./license-service";

/**
 * Claude's jobs: the co-review of the whole diff, the reading guide, and questions about lines,
 * each followed on the live stream until it ends.
 */
export interface IJobService {
  /** The connection is (back) up: pick its state up again, so nothing said while away is missed. */
  catchUp(): void;
  handleEvent(event: LiveEvent): void;
  /** Claude arranges the files into chapters, in the order to read them. */
  guide(): Promise<void>;
  /**
   * Claude reads the review threads of recently merged pull requests and adds the problems raised
   * in more than one to REVIEW.md, a change in the diff to keep or not.
   */
  learn(): Promise<void>;
  /** Claude reviews the whole diff, with a focus; what survives nit's checks arrives as proposed comments. */
  coreview(lens?: Lens, scope?: "new" | "all"): Promise<void>;
  /**
   * Reopens a conversation from earlier in the review, at its lines: on the old side for removed
   * lines (found by the file's old name, in case it was renamed).
   */
  reopen(thread: AskThread): void;
  /** Opens the ask box on the selected lines (or the cursor's line). */
  startAsk(): void;
  /** Sends the question; a follow-up continues the same conversation. */
  ask(question: string, lines?: State["asking"]): Promise<void>;
  /** The current conversation about exactly these lines, if there is one (outdated ones aren't). */
  findAskAt(at: ({ path: string } & LineRange) | null): AskThread | undefined;
  /** Forgets a conversation. */
  deleteAsk(id: string): void;
  /** Turns an answer into your draft comment on the same lines, open to edit. */
  commentFromAnswer(answer: string): void;
  /**
   * Accepting makes Claude's proposal your draft: it posts and applies like any other. The next
   * finding that waits takes the focus; after the last, it says they are all answered.
   */
  accept(id: string): void;
  /** Accepts every finding that still waits, or only those of `ids`. */
  acceptAll(ids?: readonly string[]): void;
  /**
   * Goes to the last co-review: the next finding that waits, in the code. With none waiting, the
   * AI panel, which has what it read.
   */
  openCoReview(): void;
}

export const IJobService = createServiceId<IJobService>("jobService");

/** What the service asks of nit's server. */
export type JobApi = Pick<typeof Api, "job" | "asks" | "guide" | "learn" | "coreview" | "ask" | "deleteAsk">;

export class JobService implements IJobService {
  constructor(
    private readonly state: IStore<State>,
    private readonly api: JobApi,
    private readonly notifications: INotificationService,
    private readonly review: Pick<IReviewService, "loadReview" | "getSelection">,
    private readonly drafts: Pick<IDraftsService, "focusDraft" | "startComment" | "updateDraft" | "replaceDraft">,
    private readonly navigation: Pick<INavigationService, "goToLine" | "openLocation">,
    private readonly license: ILicenseService,
    private readonly preferences: Pick<IPreferencesService, "updatePreferences">,
  ) {}

  // Handed to callbacks (a key, a sign-in's retry), so they are fields, bound.
  readonly startAsk = () => {
    const s = this.state.get();
    const file = currentFileOf(s);
    const selection = this.review.getSelection();
    if (!file || !selection || s.browse) return;
    const path = selection.side === "deletions" ? (file.prevName ?? file.name) : file.name;
    this.state.set({ asking: { path, side: selection.side, start: selection.start, end: selection.end }, peek: null });
  };
  readonly guide = () =>
    Effect.runPromise(
      this.api.guide().pipe(
        // The order arrives in the file list, and its foot says it is being made: the list is shown.
        Effect.map(({ job }) => this.started(job, this.showingFileList())),
        this.orSay("Couldn't start the guide."),
      ),
    );
  readonly learn = () => {
    // Reading GitHub comes first and takes a while.
    this.notifications.notify("Reading the last 50 merged pull requests…");
    return Effect.runPromise(
      this.api.learn().pipe(
        Effect.map(({ job }) => this.started(job)),
        Effect.catchTag("NeedsGitHub", () => Effect.sync(() => this.askForGitHub())),
        this.orSay("Couldn't read past reviews."),
      ),
    );
  };
  readonly coreview = (lens: Lens = "general", scope: "new" | "all" = "new") =>
    Effect.runPromise(
      this.api.coreview(lens, scope).pipe(
        // Its progress is in the AI panel: shown in place of whatever panel the click came from.
        Effect.map(({ job }) => this.started(job, (s) => ({ ...NO_PANEL, ...paneShown(s, "ai") }))),
        this.orSay("Couldn't start the co-review."),
      ),
    );

  catchUp() {
    // Through the job handler, so a job that ended while the connection was down still finishes here.
    void this.api.job().then(({ job }) => job && this.onJob(job), noop);
  }

  handleEvent(event: LiveEvent) {
    if (event.type === "job") return this.onJob(event.job);
    if (event.type === "delta")
      this.state.set((s) =>
        s.job?.state === "running" ? { job: { ...s.job, answer: s.job.answer + event.text } } : {},
      );
  }

  reopen(thread: AskThread) {
    const index = this.state
      .get()
      .files.findIndex((f) => (thread.side === "deletions" ? (f.prevName ?? f.name) : f.name) === thread.path);
    if (index === -1) return this.notifications.error(`${thread.path} isn't in this review any more.`);
    this.state.set({ beside: null });
    void this.navigation.goToLine(index, thread.side, thread.end);
    this.state.set({
      asking: { path: thread.path, side: thread.side, start: thread.start, end: thread.end, thread: thread.id },
      peek: null,
    });
  }

  async ask(question: string, lines = this.state.get().asking) {
    if (!lines || !question.trim()) return;
    // A question here is about these lines now, not a reopened conversation from before.
    const at = { path: lines.path, side: lines.side, start: lines.start, end: lines.end };
    if (this.state.get().asking?.thread) this.state.set({ asking: at });
    // A follow-up continues the lines' conversation, even one from earlier in the review.
    const s = this.state.get();
    const previous = s.job;
    const followUp =
      this.findAskAt(at)?.sessionId ??
      (previous?.kind === "ask" &&
      previous.at &&
      previous.at.path === at.path &&
      previous.at.start === at.start &&
      previous.at.end === at.end &&
      !s.asks.some((t) => t.outdated && t.sessionId === previous.sessionId)
        ? previous.sessionId
        : null);
    await Effect.runPromise(
      this.api.ask({ ...at, question, followUp }).pipe(
        Effect.map(({ job }) => this.started(job)),
        this.orSay("Couldn't ask AI."),
      ),
    );
  }

  findAskAt(at: ({ path: string } & LineRange) | null) {
    if (!at) return undefined;
    return this.state
      .get()
      .asks.find(
        (t) => !t.outdated && t.path === at.path && t.side === at.side && t.start === at.start && t.end === at.end,
      );
  }

  deleteAsk(id: string) {
    this.state.set((s) => ({ asks: s.asks.filter((t) => t.id !== id) }));
    this.api.deleteAsk(id).catch(() => this.notifications.error("Couldn't delete it. Is nit still running?"));
  }

  commentFromAnswer(answer: string) {
    const { asking: at } = this.state.get();
    if (!at || !answer.trim()) return;
    this.state.set({
      anchor: at.start === at.end ? null : { side: at.side, line: at.start },
      cursor: { side: at.side, line: at.end },
      asking: null,
    });
    this.drafts.startComment();
    const id = this.state.get().editing;
    if (id) this.drafts.updateDraft(id, { body: answer.trim() });
  }

  accept(id: string) {
    const draft = this.state.get().drafts.find((d) => d.id === id);
    if (!draft || !isWaiting(draft)) return;
    const waiting = orderFindings(this.state.get());
    const next =
      waiting[
        roundFrom(
          waiting.length,
          waiting.findIndex((d) => d.id === id),
          1,
        )
      ];
    this.drafts.replaceDraft({ ...draft, proposal: null });
    if (next && next.id !== id) this.drafts.focusDraft(next.id);
    else this.sayAnswered();
    this.notifications.info("Finding accepted", () => this.takeBack([draft]));
  }

  acceptAll(ids?: readonly string[]) {
    const all = orderFindings(this.state.get());
    const waiting = ids ? all.filter((d) => ids.includes(d.id)) : all;
    if (!waiting.length) return;
    for (const draft of waiting) this.drafts.replaceDraft({ ...draft, proposal: null });
    const said = waiting.length === 1 ? "Finding accepted" : `${waiting.length} findings accepted`;
    // Last, so it is the toast in front: the Undo.
    if (waiting.length === all.length) this.sayAnswered();
    this.notifications.info(said, () => this.takeBack(waiting));
  }

  /** Findings you accepted wait for your answer again, but for those you have changed or deleted since. */
  private takeBack(findings: Draft[]) {
    for (const { id, body, suggestion, proposal } of findings) {
      const draft = this.state.get().drafts.find((d) => d.id === id);
      if (draft && draft.body === body && draft.suggestion === suggestion)
        this.drafts.replaceDraft({ ...draft, proposal });
    }
    const only = findings[0];
    if (findings.length === 1 && only) this.drafts.focusDraft(only.id);
  }

  openCoReview() {
    const s = this.state.get();
    const waiting = orderFindings(s);
    if (!waiting.length) return this.state.set((s) => paneShown(s, "ai"));
    // From anywhere else it starts at the first; on the last it comes round again.
    const at = waiting.findIndex((d) => d.id === s.focused);
    const next = waiting[roundFrom(waiting.length, at, 1)];
    if (next) this.drafts.focusDraft(next.id);
  }

  /** Every finding has its answer: what you accepted is in your review, a click away. */
  private sayAnswered() {
    const kept = this.state.get().drafts.filter((d) => !d.proposal).length;
    this.notifications.notify(
      "All findings answered",
      kept
        ? {
            label: `Review ${kept}`,
            run: () => this.state.set((s) => paneShown(s, "comments")),
          }
        : undefined,
    );
  }

  /** The file list shown, as its toggle does it: over the code in a narrow window, beside it else. */
  private showingFileList(): Partial<State> {
    const s = this.state.get();
    if (isFilesPanelShown(s)) return {};
    return s.narrow ? { overlay: "files" } : { sidebar: true };
  }

  private openReviewerSettings() {
    this.state.set(atSettings("ai"));
  }

  /** The job a request started, unless the live stream already brought it (and maybe its end). */
  private started(job: Job, patch: Partial<State> | ((s: State) => Partial<State>) = {}) {
    this.state.set((s) => {
      const shown = typeof patch === "function" ? patch(s) : patch;
      return s.job?.id === job.id ? shown : { job, agentActivity: [], ...shown };
    });
  }

  private onJob(job: Job) {
    const previous = this.state.get().job;
    const isNew = previous?.id !== job.id;
    this.state.set((s) => ({ job, agentActivity: isNew ? [] : s.agentActivity }));
    if (previous?.id === job.id && previous.state === "running" && job.state !== "running") void this.jobFinished(job);
  }

  /** What each kind of job does again once Claude is signed in, and once it is done. */
  private readonly kinds: Record<JobKind, { retry(job: Job): void; done(job: Job): void | Promise<void> }> = {
    review: {
      retry: () => void this.coreview(),
      done: async (job) => {
        await this.review.loadReview(); // the proposals are drafts now
        const report = job.report;
        const read = report ? `Read ${report.covered.length} of ${report.files} files` : undefined;
        // An empty review is a result: what it covered is a click away.
        if (!job.found)
          return this.notifications.notify(
            "AI found nothing to raise",
            { label: "What it checked", run: () => this.state.set((s) => paneShown(s, "ai")) },
            read,
          );
        this.notifications.notify(
          `AI proposed ${counted(job.found, "comment")}`,
          {
            label: "Review",
            run: () => {
              const first = orderFindings(this.state.get())[0];
              // Answered meanwhile, from the code or the review sheet.
              if (first) this.drafts.focusDraft(first.id);
              else this.sayAnswered();
            },
          },
          read,
        );
      },
    },
    guide: {
      retry: () => void this.guide(),
      done: async () => {
        this.preferences.updatePreferences({ guided: true });
        await this.review.loadReview(); // the guide comes with the review
        // Shown where the list is; a list closed meanwhile would show nothing.
        if (!isFilesPanelShown(this.state.get()))
          this.notifications.notify("Reading order ready", {
            label: "Show",
            run: () => this.state.set(this.showingFileList()),
          });
      },
    },
    learn: {
      retry: () => void this.learn(),
      done: async (job) => {
        if (!job.found) return this.notifications.notify("No problem came up in more than one pull request");
        await this.review.loadReview(); // REVIEW.md is in the diff now
        this.notifications.notify(`Added ${counted(job.found, "rule")} to REVIEW.md`, {
          label: "Show",
          // In the diff when it changed there; else the file as it is, which has the rules all the same.
          run: () => this.navigation.openLocation({ path: "REVIEW.md", line: 1 }),
        });
      },
    },
    ask: {
      // The same question about the same lines, wherever you are by then.
      retry: (job) => {
        if (!job.at) return;
        this.state.set({ asking: job.at, peek: null });
        void this.ask(job.question ?? "", job.at);
      },
      // A finished answer is saved with its lines' conversation: fetch those to show it there.
      done: () => void this.api.asks().then((asks) => this.state.set({ asks }), noop),
    },
  };

  private async jobFinished(job: Job) {
    const kind = this.kinds[job.kind];
    // Claude needs signing in (modules/ai/ui/SignIn.tsx asks); the retry reruns what failed once it is.
    if (job.needs === "claude-sign-in") return this.state.set({ signIn: { retry: () => kind.retry(job) } });
    if (job.state === "failed") {
      // An open ask box shows its own error.
      if (job.kind === "ask" && this.state.get().asking) return;
      if (job.needs === "codex-sign-in" || job.needs === "openai-key")
        return this.notifications.notify(`${job.error} Run \`codex login\`, or add an OpenAI key.`, {
          label: "Settings",
          run: () => this.openReviewerSettings(),
        });
      return this.notifications.error(job.error ? `AI couldn't finish: ${job.error}` : "AI couldn't finish.");
    }
    if (job.state === "stopped") return;
    await kind.done(job);
  }

  private askForGitHub() {
    this.notifications.notify("Sign in to GitHub to read past reviews.", {
      label: "Sign in",
      run: () => this.state.set(atPlugin("github")),
    });
  }

  /** A start that failed is said, whichever way it did: nothing is left for its caller to catch. */
  private orSay(fallback: string) {
    return Effect.catch((failure: NotStarted) =>
      Effect.sync(() => sayAiNotStarted(failure, fallback, this.notifications, this.license)),
    );
  }
}
