import { Effect } from "effect";
import { type Actor, createActor, createAsyncLogic, setup, types, waitFor } from "xstate";
import { type IDraftsService, NotSaved } from "~/modules/comments/drafts-service";
import type { IReviewService } from "~/modules/review/review-service";
import { Emitter, type Event } from "~/shared/lib/event";
import { Disposable, noop, toDisposable } from "~/shared/lib/lifecycle";
import { counted } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import type { api as Api, NotStarted } from "~/shared/server/api";
import type { AgentRun, Draft, LiveEvent } from "~/shared/server/wire";
import type { INotificationService } from "~/shared/services/notification-service";
import { paneShown } from "~/shared/sheets";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import { runningIdOf, type State } from "~/shared/state/state";
import { type AgentNews, type AnswerAt, afterLooking, answersOf, isWriting, newAnswers } from "./agent-news";
import type { ILicenseService } from "./license-service";
import { sayAiNotStarted } from "./license-service";

/** The store's fields this service owns (the agent's run, its live activity, its panel), and what it opens. */
export type AgentSlice = State;

/**
 * The agent pass that applies drafts: start it, follow its live stream, and when it ends reload
 * the review (the files changed) and say what it did. Claude's other jobs are the job service's.
 */
export interface IAgentService {
  /** The connection is (back) up: pick its state up again, so nothing said while away is missed. */
  catchUp(): void;
  handleEvent(event: LiveEvent): void;
  /** Starts a pass that applies these drafts (all of them without `ids`). */
  apply(ids?: string[]): Promise<void>;
  /**
   * Stops what AI is doing: an agent pass, or a job (a co-review, an answer). Until it ends,
   * `stopping` names it, so its Stop button says so; a stop nit's server didn't take is said.
   */
  stop(): Promise<void>;
  /** The id of the pass or job a stop was asked for. It names one that ended until the next stop. */
  readonly stopping: string | null;
  readonly onDidChangeStopping: Event<void>;
  /** Puts back what the last pass changed; files you edited since are kept and named. */
  undo(): Promise<void>;
  /** Shows only what the last pass changed. */
  showChanges(): void;
  /**
   * Your coding agent's changes for these answers, or for all you haven't looked at yet. Looked
   * at, they are news no more.
   */
  showAnswers(answers?: AnswerAt[]): void;
  /** Brings the review up to what your coding agent changed now, though you are writing. */
  bringIn(): Promise<void>;
  /** You don't need to look at what your coding agent changed. */
  dismissNews(): void;
}

export const IAgentService = createServiceId<IAgentService>("agentService");

/** What the service asks of nit's server. */
export type AgentApi = Pick<typeof Api, "agent" | "applyAgent" | "stopAgent" | "undoAgent" | "desk">;

/** The agent's live activity is kept to its last lines. */
const MAX_ACTIVITY = 300;

/** Stopping what AI does: asked for once for each pass or job, and forgotten where nit didn't take it. */
const stopMachine = setup({
  schemas: { context: types<{ id: string | null }>(), events: { STOP: types<{ id: string }>() } },
  actors: { ask: createAsyncLogic<void>({ run: async () => {} }) },
}).createMachine({
  context: { id: null },
  initial: "resting",
  on: {
    STOP: ({ context, event }) => {
      if (event.id !== context.id) return { target: ".asking", reenter: true, context: { id: event.id } };
      return undefined;
    },
  },
  states: {
    resting: {},
    asking: {
      invoke: {
        src: "ask",
        onDone: { target: "resting" },
        onError: { target: "resting", context: { id: null } },
      },
    },
  },
});

/**
 * Your coding agent's news: answers wait while you are writing, else the review is brought up to
 * them. More answers while it is start that again: the review was still on its way to the last ones.
 */
const newsMachine = setup({
  schemas: {
    context: types<{ answers: AgentNews["answers"] }>(),
    events: {
      ANSWERED: types<{ answers: AgentNews["answers"] }>(),
      LOOKED: types<{ answers: AgentNews["answers"] }>(),
      /** You stopped writing, or asked for them though you write. */
      BRING_IN: types<object>(),
      DISMISS: types<object>(),
    },
  },
  actors: { bringIn: createAsyncLogic<void>({ run: async () => {} }) },
  guards: { isWriting: (): boolean => false },
}).createMachine({
  context: { answers: [] },
  initial: "none",
  on: {
    ANSWERED: ({ context, event, guards }) => {
      const answers = [...context.answers, ...event.answers];
      return guards.isWriting()
        ? { target: ".waiting", context: { answers } }
        : { target: ".loading", reenter: true, context: { answers } };
    },
    LOOKED: ({ event }) =>
      event.answers.length ? { context: { answers: event.answers } } : { target: ".none", context: { answers: [] } },
    DISMISS: { target: ".none", context: { answers: [] } },
  },
  states: {
    none: {},
    waiting: { on: { BRING_IN: { target: "loading" } } },
    loading: { invoke: { src: "bringIn", onDone: { target: "in" }, onError: { target: "in" } } },
    in: {},
  },
});

export class AgentService extends Disposable implements IAgentService {
  private readonly stopActor: Actor<typeof stopMachine>;
  private readonly newsActor: Actor<typeof newsMachine>;
  private readonly stoppingEmitter = this.register(new Emitter<void>());
  readonly onDidChangeStopping = this.stoppingEmitter.event;

  constructor(
    private readonly state: IStore<AgentSlice>,
    private readonly api: AgentApi,
    private readonly notifications: INotificationService,
    private readonly review: Pick<IReviewService, "loadReview" | "refreshFromCode">,
    private readonly license: ILicenseService,
    private readonly drafts: Pick<IDraftsService, "readyToPost">,
  ) {
    super();
    this.stopActor = createActor(
      stopMachine.provide({
        actors: {
          ask: createAsyncLogic({
            run: () =>
              api.stopAgent().then(noop, (error) => {
                notifications.error("Couldn't stop AI. It is still working.");
                throw error;
              }),
          }),
        },
      }),
    );
    let stopping: string | null = null;
    const stopSubscription = this.stopActor.subscribe(({ context }) => {
      if (context.id === stopping) return;
      stopping = context.id;
      this.stoppingEmitter.fire();
    });
    this.newsActor = createActor(
      newsMachine.provide({
        actors: { bringIn: createAsyncLogic({ run: () => review.refreshFromCode({ quiet: true }) }) },
        guards: { isWriting: () => isWriting(state.get()) },
      }),
    );
    let news = this.newsActor.getSnapshot();
    const newsSubscription = this.newsActor.subscribe((now) => {
      if (now.value === news.value && now.context === news.context) return;
      news = now;
      state.set({ agentNews: now.value === "none" ? null : { answers: now.context.answers, state: now.value } });
    });
    for (const flow of [this.stopActor, this.newsActor]) {
      flow.start();
      this.register(toDisposable(() => flow.stop()));
    }
    this.register(toDisposable(() => stopSubscription.unsubscribe()));
    this.register(toDisposable(() => newsSubscription.unsubscribe()));
    // An answer that came while you were writing: its changes come in once you're done.
    this.register(
      state.onDidChange(() => {
        if (this.newsActor.getSnapshot().matches("waiting") && !isWriting(state.get())) void this.bringIn();
      }),
    );
  }

  // Handed to callbacks (a toast's button, a sign-in's retry), so they are fields, bound.
  readonly stop = async () => {
    const id = runningIdOf(this.state.get());
    if (!id) return;
    this.stopActor.send({ type: "STOP", id });
    await waitFor(this.stopActor, (now) => !now.matches("asking"));
  };
  get stopping() {
    return this.stopActor.getSnapshot().context.id;
  }
  readonly showChanges = () => this.state.set({ view: "agent", changesOf: null, browse: null, peek: null });

  readonly showAnswers = (answers?: AnswerAt[]) => {
    const s = this.state.get();
    const looked = (answers ?? answersOf(s)).map(({ id, at }) => ({ id, at }));
    if (!looked.length) return;
    this.newsActor.send({ type: "LOOKED", answers: afterLooking(s.agentNews, looked)?.answers ?? [] });
    this.state.set({ view: "agent", changesOf: looked, browse: null, peek: null });
  };

  readonly bringIn = async () => {
    this.newsActor.send({ type: "BRING_IN" });
    await waitFor(this.newsActor, (now) => !now.matches("loading"));
  };

  readonly dismissNews = () => this.newsActor.send({ type: "DISMISS" });

  /** Your coding agent answered: what it changed is news, and comes in at once unless you are writing. */
  private onAnswers(drafts: Draft[]) {
    const answers = newAnswers(this.state.get().drafts, drafts);
    if (answers.length) this.newsActor.send({ type: "ANSWERED", answers });
  }

  catchUp() {
    // Through the run handler, so a pass that ended while the connection was down still finishes here.
    void this.api.agent().then(({ run }) => (run ? this.onRun(run) : this.state.set({ agent: null })), noop);
    // Your coding agent may have taken comments, or gone, while the connection was down.
    void this.api.desk().then((desk) => this.state.set({ desk }), noop);
  }

  handleEvent(event: LiveEvent) {
    if (event.type === "run") return this.onRun(event.run);
    if (event.type === "desk") return this.state.set({ desk: { listening: event.listening, working: event.working } });
    if (event.type === "drafts") return this.onAnswers(event.drafts);
    if (event.type !== "tool" && event.type !== "text") return;
    const item =
      event.type === "tool"
        ? { kind: "tool" as const, tool: event.tool, target: event.target }
        : { kind: "text" as const, text: event.text };
    this.state.set((s) => ({ agentActivity: [...s.agentActivity, item].slice(-MAX_ACTIVITY) }));
  }

  apply(ids?: string[]) {
    const say = (failure: NotStarted) =>
      Effect.sync(() => sayAiNotStarted(failure, "Couldn't start AI.", this.notifications, this.license));
    return Effect.runPromise(
      // The comments on screen, saved as they stand: nit applies those (or the ones named), not
      // whatever it still holds from before.
      Effect.tryPromise({ try: () => this.drafts.readyToPost(), catch: () => new NotSaved() }).pipe(
        Effect.andThen((onScreen) => this.api.applyAgent(ids ?? onScreen)),
        // The live stream may have brought this pass, and maybe its end, before the answer did.
        Effect.map(({ run }) =>
          this.state.set((s) => ({
            ...(s.agent?.id === run.id ? {} : { agent: run, agentActivity: [] }),
            ...paneShown(s, "ai"),
          })),
        ),
        Effect.catchTags({
          NotSaved: () =>
            Effect.sync(() =>
              this.notifications.error("nit couldn't save your comments, so AI wasn't started. Is nit still running?"),
            ),
          Locked: say,
          Refused: say,
          Unsure: say,
        }),
      ),
    );
  }

  async undo() {
    try {
      const result = await this.api.undoAgent();
      this.state.set({ view: "review" });
      await this.review.loadReview();
      this.notifications.info(
        result.kept.length
          ? `Undid ${result.restored.length} files; kept ${result.kept.join(", ")} (edited since)`
          : `Undid AI's changes to ${counted(result.restored.length, "file")}`,
      );
    } catch (error) {
      this.notifications.error("Couldn't undo", { why: reasonOf(error) });
    }
  }

  /** Claude needs signing in; `retry` reruns what failed once it is (modules/ai/ui/SignIn.tsx asks). */
  private askToSignIn(retry: (() => void) | null) {
    this.state.set({ signIn: { retry } });
  }

  private onRun(run: AgentRun) {
    const previous = this.state.get().agent;
    const isNew = previous?.id !== run.id;
    this.state.set((s) => ({ agent: run, agentActivity: isNew ? [] : s.agentActivity }));
    if (previous?.id === run.id && previous.state === "running" && run.state !== "running") void this.runFinished(run);
  }

  private async runFinished(run: AgentRun) {
    await this.review.loadReview(); // the agent's edits are in the review's diff now
    if (run.needs === "claude-sign-in") return this.askToSignIn(() => void this.apply(run.drafts));
    if (run.state === "failed")
      return this.notifications.error(run.error ? `AI couldn't finish: ${run.error}` : "AI couldn't finish.");
    if (run.state === "stopped")
      return this.notifications.info("Stopped. What AI changed so far is kept; undo puts it back.");
    const done = run.outcomes.filter((o) => o.status === "done").length;
    const files = run.files.length;
    this.notifications.notify(
      `AI applied ${done} of ${run.drafts.length} comments · ${counted(files, "file")} changed`,
      files ? { label: "Show changes", run: this.showChanges } : undefined,
    );
  }
}
