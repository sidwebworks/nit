import { type Actor, createActor, createCallbackLogic, type EventObject, setup, types } from "xstate";
import { disposableTimeout } from "../lib/async";
import { Emitter, onDom } from "../lib/event";
import { DisposableStore, type IDisposable, noop, toDisposable } from "../lib/lifecycle";
import type { LoadEvent } from "../lib/work";
import { type Locked, NotConnected, type Refused, refusalOf, rememberAsked } from "./answers";
// The frames, operations and problems as the server writes them (`crates/nit`, generated).
import type { ClientFrame, Operation, Ops, Problem, ServerFrame } from "./nit";

/** Who hears a topic. */
export type Subscriber = {
  onEvent(event: unknown): void;
  /**
   * The topic is heard. `resumed` is false when events may have been missed: on the first
   * subscription, and when the server couldn't resume from the last cursor. The subscriber then
   * reads its state again.
   */
  onSubscribed?(resumed: boolean): void;
  /** The topic was ended with a problem that won't pass: it isn't subscribed to again. */
  onEnded?(problem: Problem): void;
};

export type RequestOptions = {
  /** The review a review operation is about. */
  review?: string | null;
  /** Drops the request, on the server too. */
  signal?: AbortSignal;
  /** The steps of a request that reports them (`review.load`). */
  onProgress?: (step: LoadEvent) => void;
};

export type Presence = { visible: boolean; focused: boolean };

/** Whether the page is seen and in front, and when that changes. */
export type PresenceSource = {
  now(): Presence;
  onChange(listener: () => void): IDisposable;
};

export type EventSocket = Pick<WebSocket, "send" | "close" | "readyState"> &
  Partial<Pick<WebSocket, "onopen" | "onmessage" | "onclose">>;

/** What the client needs from the browser, so a test can give its own. */
export type EventsEnvironment = { openSocket(): EventSocket };

export const browserEventsEnvironment = (): EventsEnvironment => ({
  openSocket: () => {
    // A page with no host (a file, a test) has no nit to connect to.
    if (!location.host) throw new NotConnected();
    return new WebSocket(`${location.protocol === "https:" ? "wss:" : "ws:"}//${location.host}/api/v1/events`);
  },
});

/** The browser's document and window: visibility, focus, and their changes. */
export const browserPresence = (): PresenceSource => ({
  now: () => ({ visible: !document.hidden, focused: document.hasFocus() }),
  onChange: (listener) => {
    const store = new DisposableStore();
    store.add(onDom(document, "visibilitychange", listener));
    store.add(onDom(window, "focus", listener));
    store.add(onDom(window, "blur", listener));
    return store;
  },
});

type Heard = {
  readonly subscribers: Set<Subscriber>;
  /** The last cursor heard, sent as `after` to resume. */
  cursor: string | undefined;
  /** Whether the last subscribe sent a cursor: without one, nothing could be resumed. */
  sentAfter: boolean;
  /** How long to wait before subscribing again after `ended`. */
  retryMs: number;
  again: IDisposable | null;
};

type Asking = {
  readonly op: string;
  readonly frame: Extract<ClientFrame, { type: "request" }>;
  readonly onProgress?: (step: LoadEvent) => void;
  /** It went out on a socket that opened: a later close sends it again, never fails it. */
  isSent: boolean;
  resolve(output: unknown): void;
  reject(error: unknown): void;
};

const FIRST_RETRY_MS = 500;
const MAX_RETRY_MS = 5000;

/**
 * The page's one connection to nit's server (`/api/v1/events`): topics it hears, typed requests it
 * asks, and what it tells the server (presence, drafts being written). It opens on first use and
 * reopens on its own after a close. What was subscribed is subscribed again from the last cursor,
 * and requests without an answer are sent again: they read and change nothing.
 */
export class Events implements IDisposable {
  private _actor: Actor<typeof socketMachine> | null = null;
  /** Sends a frame while the socket is open; null otherwise. */
  private _send: ((frame: ClientFrame) => void) | null = null;
  private readonly _topics = new Map<string, Heard>();
  private readonly _asking = new Map<number, Asking>();
  private _lastId = 0;
  private _presence: PresenceSource | null = null;
  /** The presence last said on this socket, so the same one isn't said twice. */
  private _saidPresence = "";
  private readonly _writing = new Map<string, string[]>();
  private readonly _didClose = new Emitter<void>();
  /** The socket closed, or couldn't open: nit may be gone. */
  readonly onDidClose = this._didClose.event;

  constructor(private readonly _environment: EventsEnvironment) {}

  /** Hears `topic` until the result is disposed. One subscription is kept for every subscriber of a topic. */
  subscribe(topic: string, subscriber: Subscriber): IDisposable {
    let heard = this._topics.get(topic);
    if (!heard) {
      heard = { subscribers: new Set(), cursor: undefined, sentAfter: false, retryMs: FIRST_RETRY_MS, again: null };
      this._topics.set(topic, heard);
      this._subscribe(topic, heard);
    }
    const kept = heard;
    kept.subscribers.add(subscriber);
    this._connect();
    return toDisposable(() => {
      if (!kept.subscribers.delete(subscriber) || kept.subscribers.size) return;
      kept.again?.dispose();
      if (this._topics.get(topic) !== kept) return;
      this._topics.delete(topic);
      this._send?.({ type: "unsubscribe", topic });
    });
  }

  /**
   * Asks a typed operation (the contract's table, `Ops` from the server). It waits for the socket
   * to open; if that try fails, it rejects with `NotConnected`, as a request to a gone server
   * fails. Once sent, a close sends it again after the reconnect. A refusal rejects with the error
   * an HTTP refusal gives (`Refused`, `Locked`); an abort sends `cancel` and rejects with the
   * signal's reason.
   */
  request<K extends keyof Ops>(op: K, input: Ops[K]["input"], options: RequestOptions = {}): Promise<Ops[K]["output"]> {
    const { review, signal, onProgress } = options;
    if (signal?.aborted) return Promise.reject(signal.reason);
    const id = ++this._lastId;
    const frame: Asking["frame"] = { type: "request", id, op: String(op), ...(review ? { review } : {}), input };
    return new Promise((resolve, reject) => {
      const drop = () => {
        if (!this._asking.delete(id)) return;
        this._send?.({ type: "cancel", id });
        reject(signal?.reason);
      };
      const stopHearing = () => signal?.removeEventListener("abort", drop);
      signal?.addEventListener("abort", drop, { once: true });
      const asking: Asking = {
        op: String(op),
        frame,
        onProgress,
        isSent: false,
        resolve: (output) => {
          stopHearing();
          resolve(output as Ops[K]["output"]);
        },
        reject: (error) => {
          stopHearing();
          reject(error);
        },
      };
      this._asking.set(id, asking);
      const wasStarted = this._actor !== null;
      this._connect();
      // Waiting to try again: a question is reason enough to try now.
      if (!this._send) return void (wasStarted && this._actor?.send({ type: "RETRY" }));
      this._send(frame);
      asking.isSent = true;
    });
  }

  /**
   * Follows an operation to its end: each new step goes to `onStep`, success resolves with its
   * result, failure rejects with its problem as a `Refused` or `Locked`.
   */
  follow(operation: Operation, onStep: (step: LoadEvent) => void, asked: string): Promise<unknown> {
    let told = 0;
    const store = new DisposableStore();
    return new Promise((resolve, reject) => {
      const settle = (now: Operation) => {
        for (const step of now.steps.slice(told)) onStep(step);
        told = Math.max(told, now.steps.length);
        if (now.state === "running") return false;
        store.dispose();
        if (now.state === "succeeded") resolve(now.result);
        else reject(now.problem ? problemError(now.problem, asked) : refusalOf(500, null, asked));
        return true;
      };
      if (settle(operation)) return;
      store.add(
        this.subscribe(`operation:${operation.id}`, {
          onEvent: (event) => void settle((event as { operation: Operation }).operation),
          onEnded: (problem) => {
            store.dispose();
            reject(problemError(problem, asked));
          },
        }),
      );
    });
  }

  /** Says whether the page is seen and in front: now, on every change, and on every reconnect. */
  tellPresence(source: PresenceSource): IDisposable {
    this._presence = source;
    const changes = source.onChange(() => this._sayPresence());
    this._connect();
    this._sayPresence();
    return toDisposable(() => {
      changes.dispose();
      if (this._presence === source) this._presence = null;
    });
  }

  /** The drafts being written in `review`'s page, for your coding agent: said now, and again after a reconnect. */
  tellWriting(review: string, drafts: string[]) {
    if (drafts.length) this._writing.set(review, drafts);
    else this._writing.delete(review);
    this._connect();
    this._send?.({ type: "writing", review, drafts });
  }

  /** Closes the connection; what is still asked is rejected. A later use opens a new one. */
  dispose() {
    this._actor?.stop();
    this._actor = null;
    this._send = null;
    for (const heard of this._topics.values()) heard.again?.dispose();
    this._topics.clear();
    const asking = [...this._asking.values()];
    this._asking.clear();
    for (const a of asking) a.reject(new Error("nit's connection to this page closed."));
    this._writing.clear();
    this._presence = null;
  }

  private _connect() {
    if (this._actor) return;
    this._actor = createActor(
      socketMachine.provide({
        actors: {
          socket: createCallbackLogic<EventObject, undefined, SocketSaid>(({ sendBack }) => this._open(sendBack)),
        },
      }),
    ).start();
  }

  /** Opens a socket and says when it opens and closes; the result closes it. */
  private _open(say: (event: SocketSaid) => void) {
    let socket: EventSocket;
    try {
      socket = this._environment.openSocket();
    } catch {
      this._refuseUnsent();
      this._didClose.fire();
      say({ type: "CLOSED" });
      return noop;
    }
    let isOpen = false;
    const lost = () => {
      if (!isOpen) return;
      isOpen = false;
      this._send = null;
      for (const heard of this._topics.values()) {
        heard.again?.dispose();
        heard.again = null;
      }
    };
    socket.onopen = () => {
      isOpen = true;
      say({ type: "OPENED" });
      const send = (frame: ClientFrame) => socket.send(JSON.stringify(frame));
      this._send = send;
      this._saidPresence = "";
      this._sayPresence();
      for (const [review, drafts] of this._writing) send({ type: "writing", review, drafts });
      for (const [topic, heard] of this._topics) this._subscribe(topic, heard);
      for (const asking of this._asking.values()) {
        send(asking.frame);
        asking.isSent = true;
      }
    };
    socket.onmessage = (message) => this._receive(JSON.parse(message.data as string) as ServerFrame);
    socket.onclose = () => {
      if (!isOpen) this._refuseUnsent();
      lost();
      this._didClose.fire();
      say({ type: "CLOSED" });
    };
    return () => {
      socket.onclose = null;
      socket.onmessage = null;
      lost();
      socket.close();
    };
  }

  /** The socket didn't open: what was never sent fails, as a request to a gone server does. */
  private _refuseUnsent() {
    for (const [id, asking] of this._asking) {
      if (asking.isSent) continue;
      this._asking.delete(id);
      const error = new NotConnected();
      rememberAsked(error, asking.op);
      asking.reject(error);
    }
  }

  private _subscribe(topic: string, heard: Heard) {
    if (!this._send) return;
    heard.sentAfter = heard.cursor !== undefined;
    this._send({ type: "subscribe", topic, ...(heard.cursor !== undefined ? { after: heard.cursor } : {}) });
  }

  private _sayPresence() {
    if (!this._presence || !this._send) return;
    const presence = this._presence.now();
    const said = `${presence.visible}${presence.focused}`;
    if (said === this._saidPresence) return;
    this._saidPresence = said;
    this._send({ type: "presence", ...presence });
  }

  private _receive(frame: ServerFrame) {
    switch (frame.type) {
      case "subscribed": {
        const heard = this._topics.get(frame.topic);
        const resumed = frame.resumed && !!heard?.sentAfter;
        for (const subscriber of [...(heard?.subscribers ?? [])]) subscriber.onSubscribed?.(resumed);
        return;
      }
      case "event": {
        const heard = this._topics.get(frame.topic);
        if (!heard) return;
        heard.cursor = frame.cursor;
        heard.retryMs = FIRST_RETRY_MS;
        for (const subscriber of [...heard.subscribers]) subscriber.onEvent(frame.event);
        return;
      }
      case "ended":
        return this._ended(frame.topic, frame.problem);
      case "progress":
        return this._asking.get(frame.id)?.onProgress?.(frame.step);
      case "result":
      case "problem": {
        const asking = this._asking.get(frame.id);
        if (!asking) return;
        this._asking.delete(frame.id);
        if (frame.type === "result") asking.resolve(frame.output);
        else asking.reject(problemError(frame.problem, asking.op));
        return;
      }
      default:
        return;
    }
  }

  /** A topic the server stopped: subscribed to again after a pause (that reopens a review), unless it was refused for good. */
  private _ended(topic: string, problem: Problem | undefined) {
    const heard = this._topics.get(topic);
    if (!heard) return;
    if (problem && !problem.isTransient) {
      for (const subscriber of [...heard.subscribers]) subscriber.onEnded?.(problem);
      return;
    }
    heard.again?.dispose();
    heard.again = disposableTimeout(() => {
      heard.again = null;
      if (this._topics.get(topic) === heard) this._subscribe(topic, heard);
    }, heard.retryMs);
    heard.retryMs = Math.min(heard.retryMs * 2, MAX_RETRY_MS);
  }
}

/** A problem frame as the error an HTTP refusal gives. */
const problemError = (problem: Problem, asked: string): Refused | Locked => refusalOf(problem.status, problem, asked);

/** This page's connection. It opens on first use. */
export const events = new Events(browserEventsEnvironment());

/** A socket for as long as it lasts: it says when it opened and when it closed, and is closed when stopped. */
export type SocketSaid = { type: "OPENED" | "CLOSED" };

/**
 * The connection, kept up: closed (nit restarting, the laptop waking), it is opened again, waiting
 * twice as long after each try that fails, and from the start once one opened. A request made
 * while it waits tries at once.
 */
export const socketMachine = setup({
  schemas: {
    context: types<{ retryMs: number }>(),
    /** RETRY: the page asked something while waiting: it tries now. */
    events: { OPENED: types<object>(), CLOSED: types<object>(), RETRY: types<object>() },
  },
  actors: { socket: createCallbackLogic<EventObject, undefined, SocketSaid>(noop) },
  delays: { retry: ({ context }) => context.retryMs },
}).createMachine({
  context: { retryMs: FIRST_RETRY_MS },
  initial: "connected",
  states: {
    connected: {
      invoke: { src: "socket" },
      on: { OPENED: { context: { retryMs: FIRST_RETRY_MS } }, CLOSED: { target: "waiting" } },
    },
    waiting: {
      on: { RETRY: { target: "connected" } },
      after: {
        retry: ({ context }) => ({
          target: "connected",
          context: { retryMs: Math.min(context.retryMs * 2, MAX_RETRY_MS) },
        }),
      },
    },
  },
});
