import { type QueryClient, useQuery } from "@tanstack/react-query";
import { Effect } from "effect";
import { type Actor, type ActorOptions, createActor, createAsyncLogic, setup, types, waitFor } from "xstate";
import { Disposable, noop, toDisposable } from "~/shared/lib/lifecycle";
import { keepInSession, readSession, tabStorage } from "~/shared/lib/storage";
import type { Refused, Unsure } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AboutNit } from "~/shared/server/nit";
import { aboutQuery } from "~/shared/server/query";
import type { LiveEvent } from "~/shared/server/wire";
import type { INotificationService, ToastLook } from "~/shared/services/notification-service";
import { createServiceId } from "~/shared/state/service";
import type { AvailableUpdate } from "./offer";

export type UpdateFound = Extract<LiveEvent, { type: "update" }>;
export type UpdateProgress = Extract<LiveEvent, { type: "update-progress" }>;
/** The release notes asked for: after `from` up to `to` (this nit when null). */
export type WhatsNew = { from: string | null; to: string | null; upcoming: boolean };

/** The newer nit in what the server last said, null when it knows of none. */
const offerIn = ({ version, latest, install, auto }: AboutNit): AvailableUpdate | null =>
  latest ? { current: version, latest, install, auto } : null;

/** The newer nit this page knows of, for a component. It only listens: `loadStatus`, or the page itself, asks. */
export const useOffer = () => useQuery({ ...aboutQuery, enabled: false, select: offerIn }).data ?? null;
/** The same, for what is read outside React. */
export function knownOffer(queries: Pick<QueryClient, "getQueryData">) {
  const about = queries.getQueryData(aboutQuery.queryKey);
  return about ? offerIn(about) : null;
}

/** The step an update is on, in a few words. */
export function stepLabel(step: Pick<UpdateProgress, "stage" | "done" | "total">, latest: string) {
  if (step.stage === "download")
    return step.total
      ? `Downloading ${toMegabytes(step.done)} of ${toMegabytes(step.total)} MB`
      : `Downloading ${toMegabytes(step.done)} MB`;
  if (step.stage === "brew") return "Upgrading with Homebrew…";
  if (step.stage === "restart") return "Restarting…";
  // A page that loaded mid-update may not know the version yet.
  const nit = latest ? `nit ${latest}` : "nit";
  if (step.stage === "brew-download") return `Homebrew is downloading ${nit}…`;
  return step.stage === "install" ? `Installing ${nit}…` : `Updating to ${nit}…`;
}

/**
 * A newer nit: said by the badge in the page's bar (`UpdateBadge.tsx`) and in the palette, installed
 * when asked, and the page reloaded after. Whether an update is under way is the server's to say,
 * not the page's: every page reads it as it loads and hears each step, so a reload or another tab
 * shows the same thing.
 */
export interface IUpdateService {
  /** What the server holds, read as a page loads: the offer, an update under way, or one just done. */
  applyStatus(status: AboutNit): void;
  /** Asks the server for that: as a page opens, and when it isn't sure what the server said. */
  loadStatus(): Promise<void>;
  /** The nit serving the page said hello: after a restart onto another build, the page reloads once. */
  handleHello(build: string): void;
  /** A newer nit was found. */
  handleUpdateFound(update: UpdateFound): void;
  /** How an update asked for from the page is going. */
  handleProgress(progress: UpdateProgress): void;
  /** The update didn't happen; the running nit is as it was. */
  handleFailure(reason: string): void;
  /** Asks nit to update itself, and opens the badge on it; how it goes arrives on the live connection. */
  startUpdate(): Promise<void>;
  /** Shows what changed after `from` up to `to` (this nit when null); `upcoming` for a newer nit. */
  showNotes(from: string | null, to: string | null, upcoming?: boolean): void;
}

export const IUpdateService = createServiceId<IUpdateService>("updateService");

export type Updating = Pick<UpdateProgress, "stage" | "done" | "total" | "since">;
/** What this page shows of an update (the store). The newer nit itself is in the query cache (`useOffer`). */
export type UpdateStore = {
  get(): { settingsOpen: boolean };
  set(
    patch: Partial<{
      updating: Updating | null;
      updateFailed: string | null;
      updateOpen: boolean;
      whatsNew: WhatsNew;
    }>,
  ): void;
};

/** What the service needs from the browser, so a test can give its own. */
export type UpdateEnvironment = {
  /** Whether the page may load itself again now (`mayReload`), noting that it does. */
  mayReload(): boolean;
  /** What waits are counted on; the browser's own unless a test gives one it moves by hand. */
  clock?: ActorOptions<typeof updateMachine>["clock"];
  reload(): void;
  postUpdate(): Effect.Effect<unknown, Refused | Unsure>;
  /** The version this tab was last told it updated to. */
  readTold(): string | null;
  writeTold(version: string): void;
  getStatus(): Promise<AboutNit>;
  /** Tells the server this nit's notes were shown, so no other page shows them again. */
  postNotesSeen(): Promise<void>;
};

const RELOADED_KEY = "nit-reloaded";
const TOLD_KEY = "nit.update.told";
const RELOAD_GUARD_MS = 10_000;

/**
 * Whether the page may load itself again at `now`, noting that it does: not within ten seconds of
 * the last time this tab did, for a page that fails again right after (a build that changes again,
 * a code file still missing) is something else, and reloading again would loop. Where the time
 * can't be kept, never: the next load couldn't tell it reloaded.
 */
export function mayReload(now: number, session: () => Storage = tabStorage): boolean {
  if (now - Number(readSession(RELOADED_KEY, session) ?? 0) < RELOAD_GUARD_MS) return false;
  return keepInSession(RELOADED_KEY, String(now), session);
}

export const browserUpdateEnvironment: UpdateEnvironment = {
  mayReload: () => mayReload(Date.now()),
  reload: () => location.reload(),
  readTold: () => readSession(TOLD_KEY),
  writeTold: (version) => void keepInSession(TOLD_KEY, version),
  // Not kept only means another page says so too.
  postNotesSeen: () => api.notesSeen().then(noop, noop),
  getStatus: () => api.about(),
  // The server's own route: every review shares one nit.
  postUpdate: () => api.startUpdate(),
};

const toMegabytes = (bytes: number) => Math.max(1, Math.round(bytes / 1024 / 1024));

export class UpdateService extends Disposable implements IUpdateService {
  /** The build of the nit that served this page first: another one after a reconnect means reload. */
  private _firstBuild: string | null = null;
  private readonly _update: Actor<typeof updateMachine>;

  constructor(
    private readonly _notifications: INotificationService,
    private readonly _state: UpdateStore,
    private readonly _queryClient: QueryClient,
    private readonly _environment: UpdateEnvironment = browserUpdateEnvironment,
  ) {
    super();
    this._update = createActor(
      updateMachine.provide({
        actors: {
          find: createAsyncLogic({ run: () => this._foundByServer() }),
          ask: createAsyncLogic<Asked>({ run: ({ signal }) => Effect.runPromise(asked(_environment), { signal }) }),
        },
      }),
      // XState takes a clock that is there but undefined for one of its own, and breaks at the first wait.
      _environment.clock && { clock: _environment.clock },
    );
    let shown = this._update.getSnapshot().context;
    this._update.subscribe(({ context }) => {
      if (context === shown) return;
      shown = context;
      _state.set({ updating: context.step, updateFailed: context.failed });
    });
    this._update.start();
    this._register(toDisposable(() => this._update.stop()));
  }

  handleHello(build: string) {
    this._reloadOnto(build);
  }

  /** Loads the page again when another build answers than the one that served it; true when it does. */
  private _reloadOnto(build: string) {
    if (this._firstBuild === null) {
      this._firstBuild = build;
      return false;
    }
    if (build === this._firstBuild || !this._environment.mayReload()) return false;
    this._environment.reload();
    return true;
  }

  handleUpdateFound({ current, latest, install, auto }: UpdateFound) {
    const found = { version: current, latest, install, auto };
    const known = this._queryClient.setQueryData(aboutQuery.queryKey, (about) => about && { ...about, ...found });
    // Heard before the server was asked anything: what it says has this in it.
    if (!known) void this.loadStatus();
  }

  applyStatus(status: AboutNit) {
    // The page that loads next reads the status for itself.
    if (this._reloadOnto(status.build)) return;
    if (status.update?.state === "running") this.handleProgress({ type: "update-progress", ...status.update });
    // A page with no live connection hears why here.
    else this._update.send({ type: "OVER", reason: status.update?.state === "failed" ? status.update.reason : null });
    // However it was updated (here, Homebrew, install.sh), nit says what changed once: the server
    // keeps whose notes were shown, this tab that it said so.
    const { notesFrom, version } = status;
    if (notesFrom && this._environment.readTold() !== version) {
      this._environment.writeTold(version);
      void this._environment.postNotesSeen();
      this._notifications.toastManager.add({
        title: `Updated to nit ${version}`,
        data: { notes: () => this.showNotes(notesFrom, version) } satisfies ToastLook,
      });
    }
  }

  async loadStatus() {
    const status = await this._readStatus();
    if (status) this.applyStatus(status);
  }

  handleProgress({ stage, done, total, since }: UpdateProgress) {
    this._update.send({ type: "PROGRESS", step: { stage, done, total, since } });
  }

  handleFailure(reason: string) {
    this._update.send({ type: "FAILED", reason });
  }

  async startUpdate() {
    // Settings → About says how it goes in its own row, and covers the badge.
    if (!this._state.get().settingsOpen) this._state.set({ updateOpen: true });
    this._update.send({ type: "START", offer: knownOffer(this._queryClient), at: Date.now() });
    await waitFor(this._update, (now) => !now.matches("finding") && !now.matches("asking"));
  }

  /** The newer nit the server knows of, kept as this page's offer; null when it knows of none. */
  private async _foundByServer(): Promise<AvailableUpdate | null> {
    const status = await this._readStatus();
    return status && offerIn(status);
  }

  /** Asks the server now, without having it ask GitHub, and keeps the answer; null when it gave none. */
  private _readStatus(): Promise<AboutNit | null> {
    return this._queryClient
      .query({ queryKey: aboutQuery.queryKey, queryFn: this._environment.getStatus, staleTime: 0, retry: false })
      .catch(() => null);
  }

  showNotes(from: string | null, to: string | null, upcoming = false) {
    this._state.set({ whatsNew: { from, to, upcoming } });
  }
}

/** A status read this soon after the server took the update may have been asked for before it did. */
const LATE_STATUS_MS = 1000;

const NOT_STARTED = "nit couldn't start the update.";

/** What came of asking for the update: null when the server took it, else why it isn't under way. */
type Asked = { failed: string | null };
const asked = (environment: Pick<UpdateEnvironment, "postUpdate">): Effect.Effect<Asked> =>
  environment.postUpdate().pipe(
    Effect.as({ failed: null }),
    Effect.catchTags({
      Refused: (e) => Effect.succeed({ failed: e.message }),
      Unsure: () => Effect.succeed({ failed: "nit didn't answer, so the update may not have started." }),
    }),
  );

const failedFor = (failed: string) => ({ step: null, failed });

/**
 * nit's own update, as this page shows it. Pressed, it shows its first step at once; until the
 * server has taken it, and a moment after, a status that says no update is running isn't believed
 * (`OVER` does nothing there): it was read before the press, and would put the offer back.
 */
export const updateMachine = setup({
  schemas: {
    context: types<{ step: Updating | null; failed: string | null }>(),
    events: {
      /** Update was pressed (`at`), `offer` being the newer nit this page knows of. */
      START: types<{ offer: AvailableUpdate | null; at: number }>(),
      PROGRESS: types<{ step: Updating }>(),
      FAILED: types<{ reason: string }>(),
      /** The server runs no update, or the last one failed for `reason`. */
      OVER: types<{ reason: string | null }>(),
    },
  },
  states: {
    resting: {},
    finding: { schemas: { input: types<{ at: number }>() } },
    asking: { schemas: { input: types<{ at: number }>() } },
    settling: {},
    running: {},
  },
  actors: {
    find: createAsyncLogic<AvailableUpdate | null>({ run: async () => null }),
    ask: createAsyncLogic<Asked>({ run: async () => ({ failed: NOT_STARTED }) }),
  },
  delays: { settled: LATE_STATUS_MS },
}).createMachine({
  context: { step: null, failed: null },
  initial: "resting",
  on: {
    PROGRESS: ({ event }) => ({ target: ".running", context: { step: event.step, failed: null } }),
    FAILED: ({ event }) => ({ target: ".resting", context: failedFor(event.reason) }),
  },
  states: {
    /** Nothing under way: the offer, or why the last update failed. */
    resting: {
      on: {
        START: ({ event }) => {
          // Built from source: nit can't update it, and the badge says how to.
          if (event.offer?.install === "source") return;
          const input = { at: event.at };
          return event.offer ? { target: "asking", input } : { target: "finding", input };
        },
      },
    },
    /** Settings can show a newer nit before the offer reaches this page: the server says what it found. */
    finding: {
      invoke: {
        src: "find",
        onDone: ({ event, input }) => {
          if (event.output?.install === "source") return { target: "resting" };
          if (event.output) return { target: "asking", input };
          return {
            target: "resting",
            context: failedFor("nit didn't find the newer release. Try again in a minute."),
          };
        },
        onError: { target: "resting", context: failedFor("nit couldn't look for the newer release.") },
      },
    },
    asking: {
      entry: ({ input }) => ({
        context: { step: { stage: "start", done: 0, total: 0, since: input.at }, failed: null },
      }),
      invoke: {
        src: "ask",
        onDone: ({ event }) =>
          event.output.failed === null
            ? { target: "settling" }
            : { target: "resting", context: failedFor(event.output.failed) },
        onError: { target: "resting", context: failedFor(NOT_STARTED) },
      },
      on: { PROGRESS: ({ event }) => ({ context: { step: event.step } }) },
    },
    settling: {
      on: { PROGRESS: ({ event }) => ({ context: { step: event.step } }) },
      after: { settled: { target: "running" } },
    },
    running: {
      on: { OVER: ({ event }) => ({ target: "resting", context: { step: null, failed: event.reason } }) },
    },
  },
});
