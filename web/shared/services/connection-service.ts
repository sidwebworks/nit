import { type Actor, createActor, createAsyncLogic, setup, types } from "xstate";
import { Emitter, type Event } from "../lib/event";
import { Disposable, toDisposable } from "../lib/lifecycle";
import { createServiceId } from "../state/service";
import { appScheme } from "./host-links";

/**
 * Whether nit's server is there. Something the page asked went unanswered (`lost`): the server is
 * asked again each second, and once it has been gone for a few, `unreachable` is set, which a
 * card shows with how to start nit (`app/Connection.tsx`), until it is back.
 */
export interface IConnectionService {
  /** A request, or the live connection, found no server. */
  lost(): void;
  /** The server answers again, after the page said it was gone. */
  readonly onDidReturn: Event<void>;
  /** Starts nit where its app is (the Mac app's address); false where there is none to start. */
  readonly canStart: boolean;
  start(): void;
  /**
   * After `start`: `starting` until nit answers, `stuck` once it hasn't for a while (it is then
   * started by hand); `no` before, and once nit is back.
   */
  readonly starting: Starting;
  readonly onDidChangeStarting: Event<void>;
}

export type Starting = "no" | "starting" | "stuck";

export const IConnectionService = createServiceId<IConnectionService>("connectionService");

/** What the service needs from the browser, so a test can give its own. */
export type ConnectionEnvironment = {
  /** Whether the server answers. */
  ask(): Promise<boolean>;
  /** The address nit's Mac app opens at, which starts nit; null where there is no app. */
  readonly app: string | null;
  open(url: string): void;
  readonly askEveryMs: number;
  /** How long a start may take before the page says to start nit by hand. */
  readonly startWaitMs: number;
};

export const browserConnectionEnvironment = (): ConnectionEnvironment => {
  const scheme = appScheme();
  return {
    ask: () =>
      fetch("/api/v1/about", { signal: AbortSignal.timeout(5000) }).then(
        () => true,
        () => false,
      ),
    app: scheme ? `${scheme}://start` : null,
    open: (url) => location.assign(url),
    askEveryMs: 1000,
    startWaitMs: 10_000,
  };
};

export class ConnectionService extends Disposable implements IConnectionService {
  private readonly didReturn = this.register(new Emitter<void>());
  readonly onDidReturn = this.didReturn.event;
  private readonly didChangeStarting = this.register(new Emitter<void>());
  readonly onDidChangeStarting = this.didChangeStarting.event;
  private readonly connection: Actor<typeof connectionMachine>;

  constructor(
    state: { get(): { updating: unknown }; set(patch: { unreachable: boolean }): void },
    private readonly environment: ConnectionEnvironment,
  ) {
    super();
    const { askEveryMs, startWaitMs } = environment;
    this.connection = createActor(
      connectionMachine.provide({
        actors: { ask: createAsyncLogic({ run: () => environment.ask().catch(() => false) }) },
        guards: { isUpdating: () => !!state.get().updating },
        actions: {
          say: (isGone) => {
            state.set({ unreachable: isGone });
            if (!isGone) this.didReturn.fire();
          },
        },
      }),
      { input: { askEveryMs, startWaitMs } },
    );
    let { starting } = this;
    const subscription = this.connection.subscribe(() => {
      if (starting === this.starting) return;
      starting = this.starting;
      this.didChangeStarting.fire();
    });
    this.connection.start();
    this.register(
      toDisposable(() => {
        subscription.unsubscribe();
        this.connection.stop();
      }),
    );
  }

  get canStart() {
    return this.environment.app !== null;
  }

  get starting(): Starting {
    return this.connection.getSnapshot().value.start;
  }

  start() {
    if (!this.environment.app) return;
    this.connection.send({ type: "START" });
    this.environment.open(this.environment.app);
  }

  lost() {
    this.connection.send({ type: "LOST" });
  }
}

/** How many asks in a row go unanswered before the page says so: a restart is over by then. */
const MISSES = 3;

/**
 * Whether nit's server is there, and beside it whether a start you asked for is on its way.
 * Something unanswered (`LOST`) asks the server again and again until it answers; the page says it
 * is gone only after a few misses, and not while nit's own update restarts it (which says so itself).
 */
export const connectionMachine = setup({
  schemas: {
    input: types<{ askEveryMs: number; startWaitMs: number }>(),
    context: types<{ askEveryMs: number; startWaitMs: number; misses: number; isSaid: boolean }>(),
    events: { LOST: types<object>(), START: types<object>() },
    /** It answers again: a start under way is over. */
    internalEvents: { BACK: types<object>() },
  },
  actors: { ask: createAsyncLogic<boolean>({ run: async () => false }) },
  guards: { isUpdating: (): boolean => false },
  /** Tells the page whether nit is gone. */
  actions: { say: (_isGone: boolean) => {} },
  delays: {
    askEvery: ({ context }) => context.askEveryMs,
    startWait: ({ context }) => context.startWaitMs,
  },
}).createMachine({
  context: ({ input }) => ({ ...input, misses: 0, isSaid: false }),
  type: "parallel",
  states: {
    server: {
      initial: "here",
      states: {
        here: { on: { LOST: { target: "waiting" } } },
        waiting: { after: { askEvery: { target: "asking" } } },
        asking: {
          invoke: {
            src: "ask",
            onDone: ({ context, event, guards, actions }, enq) => {
              if (event.output) {
                enq.raise({ type: "BACK" });
                if (context.isSaid) enq(actions.say, false);
                return { target: "here", context: { misses: 0, isSaid: false } };
              }
              const misses = context.misses + 1;
              const isNews = misses >= MISSES && !context.isSaid && !guards.isUpdating();
              if (isNews) enq(actions.say, true);
              return { target: "waiting", context: { misses, isSaid: context.isSaid || isNews } };
            },
          },
        },
      },
    },
    start: {
      initial: "no",
      on: { BACK: { target: ".no" } },
      states: {
        no: { on: { START: { target: "starting" } } },
        starting: {
          on: { START: { target: "starting", reenter: true } },
          after: { startWait: { target: "stuck" } },
        },
        stuck: { on: { START: { target: "starting" } } },
      },
    },
  },
});
