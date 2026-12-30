import { useActor } from "@xstate/react";
import { noop } from "~/shared/lib/lifecycle";
import { confirmMachine, type Work, workMachine } from "~/shared/lib/work";

/**
 * A component's own piece of work (`workMachine`): `start` it, and draw where it is. `of` names
 * what it is about. `isSlow` is when it is worth a spinner. What must be said though the component
 * has gone (a toast) is said by the work itself; started from there (Try again), it still runs.
 */
export function useWork(options?: { isDoneBrief?: boolean }) {
  const [now, send, actor] = useActor(workMachine, { input: options });
  return {
    isWorking: now.matches("working"),
    isSlow: now.matches({ working: "slow" }),
    isDone: now.matches("done"),
    error: now.matches("failed") ? now.context.error : null,
    of: now.context.of,
    /** How many times it has failed: a `key` that puts back what a failure took (a field's text). */
    failures: now.context.failures,
    /** Whether it works right now, for a handler that runs before the next draw. */
    isBusy: () => actor.getSnapshot().matches("working"),
    start: (work: Work, of?: string) => {
      if (actor.getSnapshot().status === "stopped") void work().catch(noop);
      else send({ type: "START", work, ...(of !== undefined ? { of } : {}) });
    },
    clear: () => send({ type: "CLEAR" }),
  };
}

/**
 * A click whose handler returns a promise is work under way until that promise settles, either
 * way: no second click is taken meanwhile, and `pending` turns true once it has run long enough
 * to be worth saying.
 */
export function usePending<E>(onClick: ((event: E) => unknown) | undefined) {
  const { isSlow, isBusy, start } = useWork();
  const click = (event: E) => {
    if (isBusy()) return;
    const result = onClick?.(event);
    if (result instanceof Promise) start(() => result);
  };
  return [isSlow, click] as const;
}

/** A button that asks before it does something for good: `press` asks, then does it. */
export function useConfirm(options?: { isBrief?: boolean }) {
  const [now, send, actor] = useActor(confirmMachine, { input: options });
  return {
    /** The question stands, or what it asked about is being done. */
    isAsking: !now.matches("resting"),
    press: async (run: () => unknown) => {
      const isSure = actor.getSnapshot().matches("asking");
      send({ type: "PRESS" });
      if (!isSure) return;
      await doing(run, () => send({ type: "ENDED" }));
    },
    leave: () => send({ type: "LEAVE" }),
  };
}

async function doing(run: () => unknown, onEnd: () => void) {
  try {
    await run();
  } finally {
    onEnd();
  }
}
