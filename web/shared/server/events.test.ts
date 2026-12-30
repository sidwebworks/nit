import { expect, test } from "bun:test";
import { Emitter } from "../lib/event";
import { onTestClock, wait } from "../lib/test-clock";
import type { LoadEvent } from "../lib/work";
import { Locked, NotConnected, Refused } from "./answers";
import { Events } from "./events";
import type { ClientFrame, Operation, Problem, ServerFrame } from "./nit";

onTestClock();

/** Enough of a WebSocket for the client: what it sent, and the handlers it set. */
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
  drop() {
    this.readyState = 3;
    this.onclose?.({} as CloseEvent);
  }
}

function setUp() {
  const sockets: FakeSocket[] = [];
  const events = new Events({
    openSocket: () => {
      const socket = new FakeSocket();
      sockets.push(socket);
      return socket as unknown as WebSocket;
    },
  });
  const ask = (op: string, input: unknown, options?: Parameters<Events["request"]>[2]) =>
    (events.request as (op: string, input: unknown, options?: Parameters<Events["request"]>[2]) => Promise<unknown>)(
      op,
      input,
      options,
    );
  return { events, sockets, ask };
}

/** A refusal as the server writes it. */
const problem = (status: number, code: string, detail: string, isTransient = false): Problem => ({
  type: `urn:nit:problem:${code}`,
  title: "Refused",
  status,
  detail,
  code,
  isTransient,
});

const socketAt = (sockets: FakeSocket[], index: number): FakeSocket => {
  const socket = sockets[index];
  if (!socket) throw new Error(`no socket ${index}`);
  return socket;
};

const requestsIn = (socket: FakeSocket) =>
  socket.sent.filter((f): f is Extract<ClientFrame, { type: "request" }> => f.type === "request");

const at = <T>(items: readonly T[], index: number): T => {
  const item = items[index];
  if (item === undefined) throw new Error(`no item ${index}`);
  return item;
};

test("nothing opens until the page uses the connection, and a request waits for it to open", async () => {
  const { sockets, ask, events } = setUp();
  expect(sockets.length).toBe(0);
  const answer = ask("file.read", { path: "a.ts" }, { review: "r1" });
  expect(sockets.length).toBe(1);
  expect(socketAt(sockets, 0).sent).toEqual([]);
  socketAt(sockets, 0).open();
  const request = at(requestsIn(socketAt(sockets, 0)), 0);
  expect(request).toEqual({ type: "request", id: request.id, op: "file.read", review: "r1", input: { path: "a.ts" } });
  socketAt(sockets, 0).receive({ type: "result", id: request.id, output: { old: "a", new: "b" } });
  expect(await answer).toEqual({ old: "a", new: "b" });
  events.dispose();
});

test("requests are answered in any order, and a request's steps go to its own listener", async () => {
  const { sockets, ask, events } = setUp();
  const steps: LoadEvent[] = [];
  const slow = ask("review.load", { hide: [] }, { onProgress: (step) => steps.push(step) });
  const quick = ask("change.rating", {});
  socketAt(sockets, 0).open();
  const load = at(requestsIn(socketAt(sockets, 0)), 0);
  const rating = at(requestsIn(socketAt(sockets, 0)), 1);
  socketAt(sockets, 0).receive({ type: "progress", id: load.id, step: { start: "Reading the diff" } });
  socketAt(sockets, 0).receive({ type: "result", id: rating.id, output: { score: 1 } });
  expect(await quick).toEqual({ score: 1 });
  socketAt(sockets, 0).receive({ type: "progress", id: load.id, step: { done: "Reading the diff", ms: 3 } });
  socketAt(sockets, 0).receive({ type: "result", id: load.id, output: { rev: "x" } });
  expect(await slow).toEqual({ rev: "x" });
  expect(steps).toEqual([{ start: "Reading the diff" }, { done: "Reading the diff", ms: 3 }]);
  events.dispose();
});

test("a refused request rejects with the error an HTTP refusal gives", async () => {
  const { sockets, ask, events } = setUp();
  const refused = ask("file.read", { path: "gone.ts" });
  const locked = ask("change.rating", {});
  socketAt(sockets, 0).open();
  const file = at(requestsIn(socketAt(sockets, 0)), 0);
  const rating = at(requestsIn(socketAt(sockets, 0)), 1);
  socketAt(sockets, 0).receive({
    type: "problem",
    id: file.id,
    problem: problem(404, "not_found", "gone.ts isn't in the review."),
  });
  socketAt(sockets, 0).receive({
    type: "problem",
    id: rating.id,
    problem: { ...problem(402, "locked", "AI is part of nit Pro."), locked: { locked: "community" } },
  });
  const error = await refused.catch((e: unknown) => e);
  expect(error).toBeInstanceOf(Refused);
  expect(error).toMatchObject({
    message: "gone.ts isn't in the review.",
    status: 404,
    code: "not_found",
    asked: "file.read",
  });
  expect(await locked.catch((e: unknown) => e)).toMatchObject({ _tag: "Locked", reason: "community" });
  expect(await locked.catch((e: unknown) => e)).toBeInstanceOf(Locked);
  events.dispose();
});

test("a request nobody wants any more is cancelled on the server too, and its late answer is ignored", async () => {
  const { sockets, ask, events } = setUp();
  const wanted = new AbortController();
  const answer = ask("change.impact", {}, { signal: wanted.signal });
  socketAt(sockets, 0).open();
  const request = at(requestsIn(socketAt(sockets, 0)), 0);
  wanted.abort(new Error("newer version"));
  await expect(answer).rejects.toThrow("newer version");
  expect(socketAt(sockets, 0).sent.at(-1)).toEqual({ type: "cancel", id: request.id });
  socketAt(sockets, 0).receive({ type: "result", id: request.id, output: {} });
  // Aborted before it was sent: nothing goes out.
  const early = new AbortController();
  early.abort(new Error("gone"));
  await expect(ask("change.impact", {}, { signal: early.signal })).rejects.toThrow("gone");
  expect(requestsIn(socketAt(sockets, 0)).length).toBe(1);
  events.dispose();
});

test("requests without an answer are sent again after a reconnect, and answered there", async () => {
  const { sockets, ask, events } = setUp();
  const answer = ask("commits.list", {}, { review: "r1" });
  socketAt(sockets, 0).open();
  const first = at(requestsIn(socketAt(sockets, 0)), 0);
  socketAt(sockets, 0).drop();
  await wait(550);
  expect(sockets.length).toBe(2);
  socketAt(sockets, 1).open();
  const again = at(requestsIn(socketAt(sockets, 1)), 0);
  expect(again).toEqual(first);
  socketAt(sockets, 1).receive({ type: "result", id: again.id, output: { own: true, commits: [] } });
  expect(await answer).toEqual({ own: true, commits: [] });
  events.dispose();
});

test("a request never sent fails once its connection doesn't open; one already sent waits for the next", async () => {
  const { sockets, ask, events } = setUp();
  const sent = ask("commits.list", {});
  socketAt(sockets, 0).open();
  socketAt(sockets, 0).drop();
  const unsent = ask("files.all", {});
  await wait(550);
  socketAt(sockets, 1).drop(); // closed without opening: nit is gone
  expect(await unsent.catch((e: unknown) => e)).toBeInstanceOf(NotConnected);
  // A question asked while it waits to try again tries at once.
  const asked = ask("files.all", {});
  expect(sockets.length).toBe(3);
  socketAt(sockets, 2).open();
  const again = at(requestsIn(socketAt(sockets, 2)), 0);
  const next = at(requestsIn(socketAt(sockets, 2)), 1);
  expect([again.op, next.op]).toEqual(["commits.list", "files.all"]);
  socketAt(sockets, 2).receive({ type: "result", id: again.id, output: [] });
  socketAt(sockets, 2).receive({ type: "result", id: next.id, output: ["a.ts"] });
  expect(await sent).toEqual([]);
  expect(await asked).toEqual(["a.ts"]);

  const nowhere = new Events({
    openSocket: () => {
      throw new NotConnected();
    },
  });
  const nowhereAsked = nowhere.request("files.all", {});
  expect(await nowhereAsked.catch((e: unknown) => e)).toBeInstanceOf(NotConnected);
  nowhere.dispose();
  events.dispose();
});

test("a dropped connection is opened again, backing off; a disposed one is not", async () => {
  const { sockets, events } = setUp();
  events.subscribe("nit", { onEvent: () => {} });
  socketAt(sockets, 0).drop();
  await wait(550);
  expect(sockets.length).toBe(2);
  socketAt(sockets, 1).drop();
  await wait(550);
  expect(sockets.length).toBe(2); // the second wait is twice as long
  await wait(500);
  expect(sockets.length).toBe(3);
  events.dispose();
  await wait(6000);
  expect(sockets.length).toBe(3);
});

test("a topic is subscribed once for all its subscribers, and again after a reconnect from the last cursor", async () => {
  const { sockets, events } = setUp();
  const heard: unknown[] = [];
  const subscribed: boolean[] = [];
  const first = events.subscribe("review:r1", {
    onEvent: (e) => heard.push(e),
    onSubscribed: (resumed) => subscribed.push(resumed),
  });
  const second = events.subscribe("review:r1", { onEvent: (e) => heard.push(e) });
  socketAt(sockets, 0).open();
  expect(socketAt(sockets, 0).sent).toEqual([{ type: "subscribe", topic: "review:r1" }]);
  // The first subscription has nothing to resume from: whatever the server says, it is read again.
  socketAt(sockets, 0).receive({ type: "subscribed", topic: "review:r1", resumed: true });
  socketAt(sockets, 0).receive({ type: "event", topic: "review:r1", cursor: "c7", event: { type: "config" } });
  expect(heard).toEqual([{ type: "config" }, { type: "config" }]);

  socketAt(sockets, 0).drop();
  await wait(550);
  socketAt(sockets, 1).open();
  expect(socketAt(sockets, 1).sent).toEqual([{ type: "subscribe", topic: "review:r1", after: "c7" }]);
  socketAt(sockets, 1).receive({ type: "subscribed", topic: "review:r1", resumed: true });
  socketAt(sockets, 1).receive({ type: "subscribed", topic: "review:r1", resumed: false });
  expect(subscribed).toEqual([false, true, false]);

  first.dispose();
  expect(socketAt(sockets, 1).sent.length).toBe(1);
  second.dispose();
  expect(socketAt(sockets, 1).sent.at(-1)).toEqual({ type: "unsubscribe", topic: "review:r1" });
  events.dispose();
});

test("an ended topic is subscribed again after a pause, unless it was refused for good", async () => {
  const { sockets, events } = setUp();
  const ended: unknown[] = [];
  events.subscribe("review:r1", { onEvent: () => {}, onEnded: (problem) => ended.push(problem.code) });
  socketAt(sockets, 0).open();
  socketAt(sockets, 0).receive({ type: "event", topic: "review:r1", cursor: "c1", event: { type: "config" } });
  socketAt(sockets, 0).receive({ type: "ended", topic: "review:r1" });
  expect(socketAt(sockets, 0).sent.length).toBe(1);
  await wait(550);
  expect(socketAt(sockets, 0).sent.at(-1)).toEqual({ type: "subscribe", topic: "review:r1", after: "c1" });

  const gone = problem(404, "no_such_review", "There's no review r1.");
  socketAt(sockets, 0).receive({ type: "ended", topic: "review:r1", problem: gone });
  await wait(6000);
  expect(socketAt(sockets, 0).sent.length).toBe(2);
  expect(ended).toEqual(["no_such_review"]);
  events.dispose();
});

test("presence is said on open, on each change and after a reconnect; writing is said again after a reconnect", async () => {
  const { sockets, events } = setUp();
  const changed = new Emitter<void>();
  let presence = { visible: true, focused: false };
  const telling = events.tellPresence({ now: () => presence, onChange: changed.event });
  events.tellWriting("r1", ["c_1"]);
  socketAt(sockets, 0).open();
  expect(socketAt(sockets, 0).sent).toEqual([
    { type: "presence", visible: true, focused: false },
    { type: "writing", review: "r1", drafts: ["c_1"] },
  ]);
  presence = { visible: true, focused: true };
  changed.fire();
  changed.fire(); // the same again: not said twice
  events.tellWriting("r1", []);
  expect(socketAt(sockets, 0).sent.slice(2)).toEqual([
    { type: "presence", visible: true, focused: true },
    { type: "writing", review: "r1", drafts: [] },
  ]);
  events.tellWriting("r1", ["c_2"]);
  socketAt(sockets, 0).drop();
  await wait(550);
  socketAt(sockets, 1).open();
  expect(socketAt(sockets, 1).sent).toEqual([
    { type: "presence", visible: true, focused: true },
    { type: "writing", review: "r1", drafts: ["c_2"] },
  ]);
  telling.dispose();
  changed.fire();
  expect(socketAt(sockets, 1).sent.length).toBe(2);
  events.dispose();
});

test("a malformed frame is ignored without breaking the connection", async () => {
  const { sockets, ask, events } = setUp();
  const answer = ask("files.all", {});
  socketAt(sockets, 0).open();
  const request = at(requestsIn(socketAt(sockets, 0)), 0);
  const sendRaw = (data: string) => socketAt(sockets, 0).onmessage?.({ data } as MessageEvent);
  expect(() => sendRaw("{not json")).not.toThrow();
  expect(() => sendRaw(JSON.stringify({ type: "event", topic: "nit" }))).not.toThrow();
  expect(() => sendRaw(JSON.stringify({ type: "result", id: request.id }))).not.toThrow();
  expect(() => sendRaw(JSON.stringify(null))).not.toThrow();
  expect(() => sendRaw(JSON.stringify({ type: "unknown" }))).not.toThrow();
  expect(() =>
    sendRaw(
      JSON.stringify({
        type: "event",
        topic: "operation:op_1",
        cursor: "1",
        event: { type: "operation", operation: { id: "op_1" } },
      }),
    ),
  ).not.toThrow();
  socketAt(sockets, 0).receive({ type: "result", id: request.id, output: ["a.ts"] });
  expect(await answer).toEqual(["a.ts"]);
  events.dispose();
});

test("a socket that refuses a frame does not throw, and its request fails cleanly", async () => {
  const { sockets, ask, events } = setUp();
  const answer = ask("files.all", {});
  socketAt(sockets, 0).send = () => {
    throw new Error("socket is closed");
  };
  expect(() => socketAt(sockets, 0).open()).not.toThrow();
  expect(await answer.catch((e: unknown) => e)).toBeInstanceOf(NotConnected);

  const subscription = events.subscribe("nit", { onEvent: () => {} });
  expect(() => subscription.dispose()).not.toThrow();
  expect(() => events.tellWriting("r1", ["c_1"])).not.toThrow();

  socketAt(sockets, 0).drop();
  await wait(550);
  socketAt(sockets, 1).open();
  expect(requestsIn(socketAt(sockets, 1))).toEqual([]);
  events.dispose();
});

const operation = (o: Partial<Operation>): Operation => ({
  id: "op_1",
  kind: "open-review",
  state: "running",
  steps: [],
  result: null,
  problem: null,
  createdAt: 0,
  updatedAt: 0,
  ...o,
});

test("an operation is followed on its topic: each new step once, then its result or its problem", async () => {
  const { sockets, events } = setUp();
  const steps: LoadEvent[] = [];
  const opened = events.follow(
    operation({ steps: [{ start: "Fetching" }] }),
    (s) => steps.push(s),
    "POST /api/v1/opens",
  );
  socketAt(sockets, 0).open();
  expect(socketAt(sockets, 0).sent).toEqual([{ type: "subscribe", topic: "operation:op_1" }]);
  const say = (o: Partial<Operation>, cursor: string) =>
    socketAt(sockets, 0).receive({
      type: "event",
      topic: "operation:op_1",
      cursor,
      event: { type: "operation", operation: operation(o) },
    });
  say({ steps: [{ start: "Fetching" }] }, "1");
  say({ steps: [{ start: "Fetching" }, { done: "Fetching" }] }, "2");
  say({ state: "succeeded", steps: [{ start: "Fetching" }, { done: "Fetching" }], result: { id: "r9" } }, "3");
  expect(await opened).toEqual({ id: "r9" });
  expect(steps).toEqual([{ start: "Fetching" }, { done: "Fetching" }]);
  expect(socketAt(sockets, 0).sent.at(-1)).toEqual({ type: "unsubscribe", topic: "operation:op_1" });

  const failed = events.follow(operation({ id: "op_2" }), () => {}, "POST /api/v1/opens");
  socketAt(sockets, 0).receive({
    type: "event",
    topic: "operation:op_2",
    cursor: "1",
    event: {
      type: "operation",
      operation: operation({
        id: "op_2",
        state: "failed",
        problem: problem(502, "upstream_failed", "GitHub didn't answer."),
      }),
    },
  });
  expect(await failed.catch((e: unknown) => e)).toMatchObject({ _tag: "Refused", message: "GitHub didn't answer." });

  // One already over when it was started is never subscribed to.
  expect(
    await events.follow(operation({ id: "op_3", state: "succeeded", result: { id: "r3" } }), () => {}, "x"),
  ).toEqual({ id: "r3" });
  expect(socketAt(sockets, 0).sent.some((f) => f.type === "subscribe" && f.topic === "operation:op_3")).toBe(false);
  events.dispose();
});

test("an operation followed when the connection is disposed is rejected, not left waiting", async () => {
  const { sockets, events } = setUp();
  const following = events.follow(operation({ id: "op_pending" }), () => {}, "POST /api/v1/opens");
  socketAt(sockets, 0).open();
  events.dispose();
  await expect(following).rejects.toThrow("closed");
});

test("what is still asked when the connection is disposed is rejected", async () => {
  const { ask, events } = setUp();
  const answer = ask("files.all", {});
  events.dispose();
  await expect(answer).rejects.toThrow("closed");
});
