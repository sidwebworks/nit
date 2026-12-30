import { expect, test } from "bun:test";
import { type KeptBackend, keepInSession, loadKept, readSession, type Tabs } from "./storage";

function fakeBackend(start: Record<string, unknown> = {}) {
  const written = new Map<string, unknown>(Object.entries(start));
  let isFailing = false;
  const write = async (change: () => void) => {
    if (isFailing) throw new Error("QuotaExceededError");
    change();
  };
  const backend: KeptBackend = {
    entries: async () => [...written.entries()],
    set: (key, value) => write(() => written.set(key, value)),
    del: (key) => write(() => written.delete(key)),
  };
  const fail = () => {
    isFailing = true;
  };
  return { backend, written, fail };
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

test("what the browser kept is read once as the page loads, then at once from memory", async () => {
  const { backend } = fakeBackend({ "nit.home": '{"folded":true}', "not text": 3 });
  let reads = 0;
  const counted = () => {
    reads++;
    return backend.entries();
  };
  const kept = await loadKept({ backend: { ...backend, entries: counted } });
  expect(kept.read("nit.home")).toBe('{"folded":true}');
  expect(kept.read("nit.home")).toBe('{"folded":true}');
  expect(kept.read("not text")).toBeNull();
  expect(kept.read("missing")).toBeNull();
  expect(reads).toBe(1);
});

test("a change is read back at once and written through, and null removes it", async () => {
  const { backend, written } = fakeBackend({ old: "1" });
  const kept = await loadKept({ backend });
  kept.keep("new", "2");
  kept.keep("old", null);
  expect(kept.read("new")).toBe("2");
  expect(kept.keys()).toEqual(["new"]);
  await settled();
  expect([...written.entries()]).toEqual([["new", "2"]]);
});

test("a write that fails lasts for this visit, and is logged once", async () => {
  const { backend, written, fail } = fakeBackend();
  const logged: string[] = [];
  const kept = await loadKept({ backend, log: (message) => logged.push(message) });
  fail();
  kept.keep("a", "1");
  kept.keep("b", "2");
  await settled();
  expect(kept.read("a")).toBe("1");
  expect(kept.read("b")).toBe("2");
  expect(written.size).toBe(0);
  expect(logged).toHaveLength(1);
});

test("storage that can't be read, or answers too late, leaves the page with nothing kept, not waiting", async () => {
  const logged: string[] = [];
  const failing = await loadKept({
    backend: { ...fakeBackend().backend, entries: () => Promise.reject(new Error("blocked")) },
    log: (message) => logged.push(message),
  });
  expect(failing.keys()).toEqual([]);
  expect(logged).toHaveLength(1);

  const answer = Promise.withResolvers<[string, string][]>();
  const late = await loadKept({
    backend: { ...fakeBackend().backend, entries: () => answer.promise },
    waitMs: 5,
  });
  answer.resolve([["a", "1"]]);
  await settled();
  expect(late.read("a")).toBeNull();
});

test("a change made in another tab is read in this one", async () => {
  const listeners: ((event: MessageEvent) => void)[] = [];
  const tabs = (): Tabs =>
    ({
      addEventListener: (_: string, listener: (event: MessageEvent) => void) => void listeners.push(listener),
      postMessage: (data: unknown) => {
        for (const listener of listeners) listener({ data } as MessageEvent);
      },
    }) as Tabs;
  const { backend } = fakeBackend();
  const here = await loadKept({ backend, tabs: tabs() });
  const there = await loadKept({ backend, tabs: tabs() });
  there.keep("nit.home", "x");
  expect(here.read("nit.home")).toBe("x");
  there.keep("nit.home", null);
  expect(here.read("nit.home")).toBeNull();
});

test("a malformed change from another tab is ignored, and a valid one after it still applies", async () => {
  let listener: ((event: MessageEvent) => void) | null = null;
  const tabs = {
    addEventListener: (_: string, added: (event: MessageEvent) => void) => {
      listener = added;
    },
    postMessage: () => {},
  } as Tabs;
  const { backend } = fakeBackend();
  const kept = await loadKept({ backend, tabs });
  const say = (data: unknown) => listener?.({ data } as MessageEvent);
  for (const bad of [
    null,
    undefined,
    "text",
    42,
    {},
    { key: 1, value: "x" },
    { key: "bad", value: 2 },
    { key: "bad", value: undefined },
    { key: "bad", value: {} },
  ])
    say(bad);
  expect(kept.keys()).toEqual([]);
  say({ key: "good", value: "kept" });
  expect(kept.read("good")).toBe("kept");
  expect(kept.keys()).toEqual(["good"]);
});

test("disposing the kept values removes the tab listener", async () => {
  const listeners = new Set<(event: MessageEvent) => void>();
  const tabs = {
    addEventListener: (_: string, listener: (event: MessageEvent) => void) => void listeners.add(listener),
    removeEventListener: (_: string, listener: (event: MessageEvent) => void) => void listeners.delete(listener),
    postMessage: () => {},
  } as Tabs;
  const { backend } = fakeBackend();
  const kept = await loadKept({ backend, tabs });
  expect(listeners.size).toBe(1);
  kept.dispose?.();
  expect(listeners.size).toBe(0);
});

test("this tab's own storage never throws: blocked, nothing is read and nothing is kept", () => {
  const blocked = () => {
    throw new DOMException("The operation is insecure.", "SecurityError");
  };
  expect(readSession("a", blocked)).toBeNull();
  expect(keepInSession("a", "1", blocked)).toBe(false);
});

/** This tab's own storage, as the page has it. */
function fakeSession() {
  const values = new Map<string, string>();
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
    removeItem: (key: string) => void values.delete(key),
    key: (i: number) => [...values.keys()][i] ?? null,
    get length() {
      return values.size;
    },
  };
  return { session: () => storage, values };
}

test("a change the page unloaded before it was written is read and written by the next page of the tab", async () => {
  const { session, values } = fakeSession();
  const unloaded = Promise.withResolvers<void>();
  const cut = () => unloaded.promise;
  const before = await loadKept({ backend: { ...fakeBackend().backend, set: cut, del: cut }, session });
  before.keep("nit.home", "x");
  before.keep("gone", null);

  const { backend, written } = fakeBackend({ "nit.home": "old", gone: "1" });
  const after = await loadKept({ backend, session });
  expect(after.read("nit.home")).toBe("x");
  expect(after.read("gone")).toBeNull();
  await settled();
  expect([...written.entries()]).toEqual([["nit.home", "x"]]);
  expect(values.size).toBe(0);
});

test("a change waits in the tab until it is written, and a newer one of the same key waits on", async () => {
  const { session, values } = fakeSession();
  const second = Promise.withResolvers<void>();
  let writes = 0;
  const backend = { ...fakeBackend().backend, set: () => (writes++ ? second.promise : Promise.resolve()) };
  const kept = await loadKept({ backend, session });
  kept.keep("a", "1");
  kept.keep("a", "2");
  await settled();
  expect(values.get("nit.unsaved:a")).toBe('"2"');
  second.resolve();
  await settled();
  expect(values.size).toBe(0);
});
