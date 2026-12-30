import { expect, test } from "bun:test";
import type { Kept } from "~/shared/lib/storage";
import { onTestClock, wait } from "~/shared/lib/test-clock";
import type { Draft } from "~/shared/server/wire";
import { Store } from "~/shared/state/service";
import { DraftSaver, type DraftSaverSlice } from "./draft-saver";

onTestClock();

const draft = (patch: Partial<Draft> = {}): Draft => ({
  id: "a",
  path: "a.ts",
  side: "additions",
  start: 1,
  end: 1,
  body: "one",
  suggestion: null,
  anchor: [],
  replyTo: null,
  proposal: null,
  replies: [],
  createdAt: 1,
  updatedAt: 1,
  ...patch,
});

function setUp(saveDraft: (d: Draft) => Promise<Draft>) {
  const store = new Store<DraftSaverSlice>({
    drafts: [],
    saving: {},
    data: { repo: "r", branch: "b" } as DraftSaverSlice["data"],
  });
  const items = new Map<string, string>();
  const backups: Kept = {
    read: (key) => items.get(key) ?? null,
    keep: (key, value) => void (value === null ? items.delete(key) : items.set(key, value)),
    keys: () => [...items.keys()],
  };
  const inFlight = { unsaved: new Set<string>(), deleted: new Set<string>() };
  const saver = new DraftSaver(store, saveDraft, inFlight, backups);
  const saves = () => (saver as unknown as { savesById: Map<string, unknown> }).savesById;
  return { saver, store, inFlight, items, saves };
}

test("a draft's saves are dropped once the last edit is saved", async () => {
  const calls: string[] = [];
  const { saver, store, inFlight, items, saves } = setUp(async (d) => {
    calls.push(d.body);
    return d;
  });
  const first = draft();
  store.set({ drafts: [first] });
  saver.persist(first);
  expect(saves().size).toBe(1);
  await wait(350);
  expect(calls).toEqual(["one"]);
  expect(saves().size).toBe(0);
  expect(inFlight.unsaved.has("a")).toBe(false);
  expect(items.size).toBe(0);
  // Nothing is scheduled to try again later.
  await wait(4000);
  expect(calls).toEqual(["one"]);
});

test("a failed save keeps its saves so the retries go on until it lands", async () => {
  let down = true;
  const calls: string[] = [];
  const { saver, store, inFlight, saves } = setUp(async (d) => {
    calls.push(d.body);
    if (down) throw new Error("down");
    return d;
  });
  const first = draft();
  store.set({ drafts: [first] });
  saver.persist(first);
  await wait(350);
  expect(calls).toEqual(["one"]);
  expect(saves().size).toBe(1);
  expect(store.get().saving["a"]).toBe("error");
  down = false;
  await wait(3000);
  expect(calls).toEqual(["one", "one"]);
  expect(saves().size).toBe(0);
  expect(store.get().saving["a"]).toBeUndefined();
  expect(inFlight.unsaved.has("a")).toBe(false);
});

test("an edit while a save is in flight keeps the saves until the newer edit is saved", async () => {
  const first = Promise.withResolvers<Draft>();
  const calls: string[] = [];
  const { saver, store, inFlight, saves } = setUp((d) => {
    calls.push(d.body);
    return calls.length === 1 ? first.promise : Promise.resolve(d);
  });
  const one = draft();
  store.set({ drafts: [one] });
  saver.persist(one);
  await wait(300);
  expect(calls).toEqual(["one"]);
  const two = { ...one, body: "two", updatedAt: 2 };
  store.set({ drafts: [two] });
  saver.persist(two);
  first.resolve(one);
  await wait(20);
  expect(saves().size).toBe(1);
  expect(inFlight.unsaved.has("a")).toBe(true);
  await wait(300);
  expect(calls).toEqual(["one", "two"]);
  expect(saves().size).toBe(0);
  expect(inFlight.unsaved.has("a")).toBe(false);
});

test("a save already sent finishing doesn't drop a newer save of the same draft still on its way", async () => {
  const first = Promise.withResolvers<Draft>();
  const second = Promise.withResolvers<Draft>();
  let calls = 0;
  const { saver, store, saves } = setUp(() => (++calls === 1 ? first.promise : second.promise));
  const one = draft();
  store.set({ drafts: [one] });
  saver.persist(one);
  await wait(300);
  expect(calls).toBe(1);
  saver.persist(one, true);
  expect(calls).toBe(2);
  first.resolve(one);
  await wait(20);
  expect(saves().size).toBe(1);
  second.resolve(one);
  await wait(20);
  expect(saves().size).toBe(0);
});
