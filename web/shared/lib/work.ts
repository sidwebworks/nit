import { createAsyncLogic, setup, types } from "xstate";

export type Work = () => Promise<unknown>;

/** Work quicker than this shows no spinner: one that flashes for a frame reads as a glitch. */
const SLOW_AFTER_MS = 150;
/** How long "done" is said, where it is said and then taken back. */
const SAYS_DONE_MS = 4000;

const begun = ({ work, of }: { work: Work; of?: string }) => ({ input: { work }, context: { of: of ?? null } });

/**
 * One piece of work at a time: a save, a check, a click that asks nit for something. While it is
 * under way another start is ignored, so a second press never sends twice; how it ended stands
 * until the next start, or until it is cleared (you typed again).
 */
export const workMachine = setup({
  schemas: {
    input: types<{ isDoneBrief?: boolean } | undefined>(),
    context: types<{ error: unknown; of: string | null; failures: number; isDoneBrief: boolean }>(),
    events: { START: types<{ work: Work; of?: string }>(), CLEAR: types<object>() },
  },
  states: { idle: {}, working: { schemas: { input: types<{ work: Work }>() } }, done: {}, failed: {} },
  actors: { work: createAsyncLogic<unknown, Work>({ run: ({ input }) => input() }) },
  delays: { slow: SLOW_AFTER_MS, saidDone: SAYS_DONE_MS },
}).createMachine({
  context: ({ input }) => ({ error: null, of: null, failures: 0, isDoneBrief: input?.isDoneBrief ?? false }),
  initial: "idle",
  states: {
    idle: { on: { START: ({ event }) => ({ target: "working", ...begun(event) }) } },
    working: {
      invoke: {
        src: "work",
        input: ({ input }) => input.work,
        onDone: { target: "done" },
        onError: ({ context, event }) => ({
          target: "failed",
          context: { error: event.error, failures: context.failures + 1 },
        }),
      },
      initial: "quick",
      states: { quick: { after: { slow: { target: "slow" } } }, slow: {} },
    },
    done: {
      on: { START: ({ event }) => ({ target: "working", ...begun(event) }), CLEAR: { target: "idle" } },
      after: {
        saidDone: ({ context }) => {
          if (context.isDoneBrief) return { target: "idle" };
          return undefined;
        },
      },
    },
    failed: { on: { START: ({ event }) => ({ target: "working", ...begun(event) }), CLEAR: { target: "idle" } } },
  },
});

/** How long a question that takes itself back stands. */
const ASKS_FOR_MS = 3000;

/** Something that can't be undone, on a second press: the first asks. `isBrief` takes the question back after a while. */
export const confirmMachine = setup({
  schemas: {
    input: types<{ isBrief?: boolean } | undefined>(),
    context: types<{ isBrief: boolean }>(),
    events: { PRESS: types<object>(), LEAVE: types<object>(), ENDED: types<object>() },
  },
  delays: { asked: ASKS_FOR_MS },
}).createMachine({
  context: ({ input }) => ({ isBrief: input?.isBrief ?? false }),
  initial: "resting",
  states: {
    resting: { on: { PRESS: { target: "asking" } } },
    asking: {
      on: { PRESS: { target: "doing" }, LEAVE: { target: "resting" } },
      after: {
        asked: ({ context }) => {
          if (context.isBrief) return { target: "resting" };
          return undefined;
        },
      },
    },
    doing: { on: { ENDED: { target: "resting" } } },
  },
});

/** A step of work that takes a while, as a loader shows it. `startedAt` is on `performance.now()`'s clock. */
export type LoadStep = { label: string; startedAt: number; done: boolean; detail?: string; ms?: number };

/** A step as the server reports it: `start`, then `done` with what came of it. */
export type LoadEvent = { start?: string; done?: string; detail?: string; ms?: number };

/** `steps` after `event`: a new one under way, or the one of that name done. */
export function stepped(steps: LoadStep[], event: LoadEvent, now = performance.now()): LoadStep[] {
  if (event.start !== undefined) return [...steps, { label: event.start, startedAt: now, done: false }];
  return steps.map((step) =>
    step.label === event.done && !step.done
      ? {
          ...step,
          done: true,
          ...(event.detail !== undefined ? { detail: event.detail } : {}),
          ...(event.ms !== undefined ? { ms: event.ms } : {}),
        }
      : step,
  );
}
