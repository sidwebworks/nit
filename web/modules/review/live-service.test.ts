import { expect, test } from "bun:test";
import { noop, toDisposable } from "~/shared/lib/lifecycle";
import { onTestClock, wait } from "~/shared/lib/test-clock";
import { Events } from "~/shared/server/events";
import type { ClientFrame, ServerFrame } from "~/shared/server/nit";
import type { LiveEvent } from "~/shared/server/wire";
import { Store } from "~/shared/state/service";
import { type LiveHandlers, type LiveParts, LiveService, type LiveSlice } from "./live-service";

onTestClock();

/** Enough of a WebSocket for the page's connection: what it sent, and the handlers it set. */
class FakeSocket {
  readyState = 0;
  readonly sent: ClientFrame[] = [];
  onopen?: ((event: Event) => void) | null;
  onmessage?: ((event: MessageEvent) => void) | null;
  onclose?: ((event: CloseEvent) => void) | null;
  send(data: string) {
    this.sent.push(JSON.parse(data));
  }
  close() {
    this.readyState = 3;
  }
  open() {
    this.readyState = 1;
    this.onopen?.({} as Event);
  }
  receive(frame: ServerFrame) {
    this.onmessage?.({ data: JSON.stringify(frame) } as MessageEvent);
  }
}

function socketAt(sockets: readonly FakeSocket[], index: number): FakeSocket {
  const socket = sockets[index];
  if (!socket) throw new Error(`expected socket ${index}`);
  return socket;
}

function setUp({ review = "r1", drafts }: { review?: string | null; drafts?: LiveParts["drafts"] } = {}) {
  const sockets: FakeSocket[] = [];
  const events = new Events({
    openSocket: () => {
      const socket = new FakeSocket();
      sockets.push(socket);
      return socket as unknown as WebSocket;
    },
  });
  const visibility = Object.assign(new EventTarget(), { hidden: false });
  const heard: string[] = [];
  const store = new Store<LiveSlice>({ stale: null, data: null });
  const handlers = new Proxy({} as LiveHandlers, { get: (_, key) => () => void heard.push(String(key)) });
  const live = new LiveService(
    store,
    handlers,
    { events, review, visibility },
    {
      onMissed: () => heard.push("catch up"),
      onLost: () => heard.push("lost"),
      ...(drafts !== undefined ? { drafts } : {}),
    },
  );
  let cursor = 0;
  /** An event on a topic, as the server sends it. */
  const say = (topic: string, event: object) =>
    sockets.at(-1)?.receive({ type: "event", topic, cursor: String(++cursor), event: event as LiveEvent });
  return { live, events, store, sockets, heard, visibility, say };
}

test("a review's page hears nit's news and its review's events, each by its handler, and marks a change underneath", () => {
  const { live, events, store, sockets, heard, say } = setUp();
  const connection = live.connect();
  socketAt(sockets, 0).open();
  expect(socketAt(sockets, 0).sent).toEqual([
    { type: "subscribe", topic: "nit" },
    { type: "subscribe", topic: "review:r1" },
  ]);
  socketAt(sockets, 0).receive({ type: "subscribed", topic: "nit", resumed: false });
  socketAt(sockets, 0).receive({ type: "subscribed", topic: "review:r1", resumed: false });
  say("nit", { type: "hello" });
  for (const type of ["settings", "config", "github", "run"]) say("review:r1", { type });
  const stale = { commits: 2, forcePushed: false, baseMoved: false, files: false, agent: [], seen: 1 };
  say("review:r1", { type: "stale", ...stale });
  expect(heard).toEqual(["catch up", "hello", "settings", "config", "github", "run"]);
  expect(store.get().stale).toEqual(stale);
  connection.dispose();
  expect(socketAt(sockets, 0).sent.slice(-2)).toEqual([
    { type: "unsubscribe", topic: "review:r1" },
    { type: "unsubscribe", topic: "nit" },
  ]);
  events.dispose();
});

test("the Launchpad and Settings hear nit's news alone", () => {
  const { live, events, sockets, heard, say } = setUp({ review: null });
  const connection = live.connect();
  socketAt(sockets, 0).open();
  expect(socketAt(sockets, 0).sent).toEqual([{ type: "subscribe", topic: "nit" }]);
  socketAt(sockets, 0).receive({ type: "subscribed", topic: "nit", resumed: false });
  say("nit", { type: "update-progress" });
  expect(heard).toEqual(["update-progress"]);
  connection.dispose();
  events.dispose();
});

test("the review's events are read again only when some may have been missed", async () => {
  const { live, events, sockets, heard, say } = setUp();
  const connection = live.connect();
  socketAt(sockets, 0).open();
  socketAt(sockets, 0).receive({ type: "subscribed", topic: "review:r1", resumed: false });
  say("review:r1", { type: "config" });
  socketAt(sockets, 0).onclose?.({} as CloseEvent);
  await wait(550);
  socketAt(sockets, 1).open();
  expect(socketAt(sockets, 1).sent.at(-1)).toEqual({ type: "subscribe", topic: "review:r1", after: "1" });
  socketAt(sockets, 1).receive({ type: "subscribed", topic: "review:r1", resumed: true });
  expect(heard).toEqual(["catch up", "config", "lost"]);
  socketAt(sockets, 1).receive({ type: "subscribed", topic: "review:r1", resumed: false });
  expect(heard.at(-1)).toBe("catch up");
  connection.dispose();
  events.dispose();
});

test("a page says what is being written for its review, and again after a reconnect", async () => {
  let tell = (_: string[]) => {};
  const { live, events, sockets } = setUp({
    drafts: {
      tellWriting: (told) => {
        tell = told;
        told(["c_1"]);
        return toDisposable(() => {
          tell = noop;
        });
      },
    },
  });
  const connection = live.connect();
  socketAt(sockets, 0).open();
  tell([]);
  tell(["c_2"]);
  const writing = (socket: FakeSocket) => socket.sent.filter((f) => f.type === "writing");
  expect(writing(socketAt(sockets, 0))).toEqual([
    { type: "writing", review: "r1", drafts: ["c_1"] },
    { type: "writing", review: "r1", drafts: [] },
    { type: "writing", review: "r1", drafts: ["c_2"] },
  ]);
  socketAt(sockets, 0).onclose?.({} as CloseEvent);
  await wait(550);
  socketAt(sockets, 1).open();
  expect(writing(socketAt(sockets, 1))).toEqual([{ type: "writing", review: "r1", drafts: ["c_2"] }]);
  connection.dispose();
  tell(["c_3"]);
  expect(writing(socketAt(sockets, 1)).length).toBe(1);
  events.dispose();
});

test("a change found right after you come back to the tab is one the reload may have missed", () => {
  const { live, events, sockets, visibility, say } = setUp();
  let missed = 0;
  live.onDidMissChange(() => missed++);
  const connection = live.connect();
  socketAt(sockets, 0).open();
  const change = { type: "stale", commits: 0, forcePushed: false, baseMoved: false, files: true, seen: 1 };
  say("review:r1", change);
  expect(missed).toBe(0); // you were here all along: yours to refresh
  visibility.dispatchEvent(new Event("visibilitychange"));
  say("review:r1", { ...change, seen: 2 });
  expect(missed).toBe(1);
  connection.dispose();
  events.dispose();
});
