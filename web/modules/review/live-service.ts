import type { IDraftsService } from "~/modules/comments/drafts-service";
import { Emitter, type Event, onDom } from "~/shared/lib/event";
import { Disposable, DisposableStore, type IDisposable } from "~/shared/lib/lifecycle";
import { type Events, events } from "~/shared/server/events";
import type { LiveEvent } from "~/shared/server/wire";
import { createServiceId, type IStore } from "~/shared/state/service";
import type { State } from "~/shared/state/state";
import { afterChange } from "./live";

/** The store's field this service owns: what changed underneath the review since it loaded. */
export type LiveSlice = Pick<State, "stale" | "data">;

/**
 * What the page hears from its nit, on the page's one connection (`events.ts`): nit's own news
 * (`nit`: hello, updates, notifications) on every page, and on a review's page the review's events
 * (`review:{id}`: settings saved elsewhere, the pull request, the code changing underneath, the
 * agent's events).
 */
export interface ILiveService {
  /** Starts hearing; disposing the result stops. */
  connect(): IDisposable;
  /**
   * The code changed just before you came back, and the news of it only just after: the reload
   * coming back asks for may have read the code without it.
   */
  readonly onDidMissChange: Event<void>;
}

export const ILiveService = createServiceId<ILiveService>("liveService");

/**
 * What is done with each event the stream sends, by its type, so a new type of event has to be
 * given one. What changed underneath the review (`stale`) is this service's own.
 */
export type LiveHandlers = {
  [T in Exclude<LiveEvent["type"], "stale">]: (event: Extract<LiveEvent, { type: T }>) => void;
};

/** What else the service does as the connection comes and goes. */
export type LiveParts = {
  /** The review's events may have been missed (the first subscription, or one that couldn't resume): read what they would have said. */
  onMissed(): void;
  /** The connection closed: nit may be gone. */
  onLost?(): void;
  drafts?: Pick<IDraftsService, "tellWriting">;
};

/** What the service needs from the page, so a test can give its own. */
export type LiveEnvironment = {
  events: Pick<Events, "subscribe" | "tellWriting" | "onDidClose">;
  /** The page's review; null on the Launchpad and Settings, which hear nit's news alone. */
  review: string | null;
  /** Where visibility changes are heard (the document), and whether the page is hidden now. */
  visibility: EventTarget & { readonly hidden: boolean };
};

export const browserLiveEnvironment = (review: string | null): LiveEnvironment => ({
  events,
  review,
  visibility: document,
});

/** How long after you come back a change still counts as one you made before. */
const JUST_BACK_MS = 3000;

export class LiveService extends Disposable implements ILiveService {
  private readonly _onDidMissChange = this._register(new Emitter<void>());
  readonly onDidMissChange = this._onDidMissChange.event;
  private _cameBackAt = Number.NEGATIVE_INFINITY;

  constructor(
    private readonly _state: IStore<LiveSlice>,
    private readonly _handlers: LiveHandlers,
    private readonly _environment: LiveEnvironment,
    private readonly _parts: LiveParts,
  ) {
    super();
  }

  connect(): IDisposable {
    const { visibility, events, review } = this._environment;
    const { drafts, onLost, onMissed } = this._parts;
    const connection = new DisposableStore();
    connection.add(
      onDom(visibility, "visibilitychange", () => {
        if (!visibility.hidden) this._cameBackAt = performance.now();
      }),
    );
    if (onLost) connection.add(events.onDidClose(onLost));
    const hear = { onEvent: (event: unknown) => this._handleEvent(event as LiveEvent) };
    connection.add(events.subscribe("nit", hear));
    if (review) {
      connection.add(
        events.subscribe(`review:${review}`, {
          ...hear,
          onSubscribed: (resumed) => {
            if (!resumed) onMissed();
          },
        }),
      );
      if (drafts) connection.add(drafts.tellWriting((ids) => events.tellWriting(review, ids)));
    }
    return this._register(connection);
  }

  private _handleEvent(event: LiveEvent) {
    if (event.type !== "stale") return (this._handlers[event.type] as (event: LiveEvent) => void)(event);
    // What changed underneath the review: a marker for the code, the conversation in place.
    const { type: _, ...change } = event;
    this._state.set((s) => ({ stale: afterChange(s.stale, change, s.data?.seen ?? null) }));
    if (this._state.get().stale && performance.now() - this._cameBackAt < JUST_BACK_MS) this._onDidMissChange.fire();
  }
}
