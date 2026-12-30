import { type IDisposable, noop, toDisposable } from "./lifecycle";

/**
 * Time. The one file in `web/` that calls a timer function (`scripts/layers.ts` checks it):
 * everything here returns a disposable, so a delayed call ends with whatever asked for it.
 * Waiting for input to settle, throttling, queues, batches and retries are TanStack Pacer's;
 * `disposablePacer` puts one under an owner.
 */

/** Calls `run` once, `delayMs` from now, unless disposed first. */
export function disposableTimeout(run: () => void, delayMs = 0): IDisposable {
  const handle = setTimeout(run, delayMs);
  return toDisposable(() => clearTimeout(handle));
}

/** Calls `run` every `intervalMs` until disposed. */
export function disposableInterval(run: () => void, intervalMs: number): IDisposable {
  const handle = setInterval(run, intervalMs);
  return toDisposable(() => clearInterval(handle));
}

/** Calls `run` before the next paint, unless disposed first. */
export function scheduleAtNextFrame(run: () => void): IDisposable {
  const handle = requestAnimationFrame(run);
  return toDisposable(() => cancelAnimationFrame(handle));
}

/**
 * Calls `attempt` now and then once a frame until it returns true, at most `maxFrames` more times
 * (focusing an element Pierre mounts a frame or two late, say). Disposing it stops the tries.
 */
export function retryEachFrame(attempt: () => boolean, maxFrames: number): IDisposable {
  let handle: ReturnType<typeof requestAnimationFrame> | undefined;
  let framesLeft = maxFrames;
  const tryOnce = () => {
    handle = undefined;
    if (!attempt() && framesLeft-- > 0) handle = requestAnimationFrame(tryOnce);
  };
  tryOnce();
  return toDisposable(() => {
    if (handle !== undefined) cancelAnimationFrame(handle);
  });
}

/** Runs `run` for each of `items` in their order, at most `atOnce` at a time, and ends when all have. */
export async function eachOf<T>(items: readonly T[], atOnce: number, run: (item: T) => Promise<unknown>) {
  const remaining = items[Symbol.iterator]();
  const worker = async (): Promise<void> => {
    for (let pulled = remaining.next(); !pulled.done; pulled = remaining.next()) {
      await run(pulled.value);
    }
  };
  const workers = Math.min(Math.max(0, Math.floor(atOnce)), items.length);
  await Promise.all(Array.from({ length: workers }, worker));
}

/** How many frames in a row nothing moves before a follower rests: a late redraw is a frame or two behind. */
const STILL_FRAMES = 10;

/**
 * Follows something whose place only layout knows: from each `wake`, calls `move` on every frame
 * for as long as it says something moved. At rest it asks for no frames, so a page nobody touches
 * does no work.
 */
export function followMoving(move: () => boolean): IDisposable & { wake: () => void } {
  let handle: number | undefined;
  let still = 0;
  const tick = () => {
    still = move() ? 0 : still + 1;
    handle = still < STILL_FRAMES ? requestAnimationFrame(tick) : undefined;
  };
  return {
    wake() {
      still = 0;
      handle ??= requestAnimationFrame(tick);
    },
    dispose() {
      if (handle !== undefined) cancelAnimationFrame(handle);
      handle = undefined;
    },
  };
}

/**
 * Resolves once the page has painted what was just drawn (two frames on), so a message put up
 * before heavy work is seen. A hidden tab paints nothing and gets no frames, so it also resolves
 * after `maxWaitMs`: the work must not wait for a tab to be looked at.
 */
export function whenPainted(maxWaitMs = 100): Promise<void> {
  return new Promise((resolve) => {
    const giveUp = disposableTimeout(done, maxWaitMs);
    const frames =
      typeof requestAnimationFrame === "function"
        ? scheduleAtNextFrame(() => scheduleAtNextFrame(done))
        : toDisposable(noop);
    function done() {
      giveUp.dispose();
      frames.dispose();
      resolve();
    }
  });
}

/**
 * Resolves once every one of `work` has settled, or after `maxWaitMs`: for what a page is better
 * drawn with than have come in after it. One that is slower, or fails, holds nothing up.
 */
export function settledWithin(work: readonly Promise<unknown>[], maxWaitMs: number): Promise<void> {
  return new Promise((resolve) => {
    const giveUp = disposableTimeout(resolve, maxWaitMs);
    void Promise.allSettled(work).then(() => {
      giveUp.dispose();
      resolve();
    });
  });
}

/** Calls `run` when the page has nothing more pressing (soon, where the browser can't say). */
export function runWhenIdle(run: () => void): IDisposable {
  if (typeof requestIdleCallback !== "function") return disposableTimeout(run);
  const handle = requestIdleCallback(run);
  return toDisposable(() => cancelIdleCallback(handle));
}

/**
 * One delayed call that can be asked for again: `schedule()` starts the wait over, so however
 * often it is asked, `run` happens once, `delayMs` after the last ask.
 */
export class RunOnceScheduler implements IDisposable {
  private handle: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private readonly run: () => void,
    private readonly delayMs: number,
  ) {}

  get isScheduled() {
    return this.handle !== undefined;
  }

  schedule(delayMs = this.delayMs) {
    this.cancel();
    this.handle = setTimeout(() => {
      this.handle = undefined;
      this.run();
    }, delayMs);
  }

  cancel() {
    clearTimeout(this.handle);
    this.handle = undefined;
  }

  dispose() {
    this.cancel();
  }
}

/** A Pacer instance (debouncer, throttler, queuer…) that is cancelled with its owner. */
export function disposablePacer<T extends { cancel(): void }>(pacer: T): T & IDisposable {
  return Object.assign(pacer, { dispose: () => pacer.cancel() });
}
