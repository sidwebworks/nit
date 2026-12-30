import { expect, test } from "bun:test";
import type { FileDiffMetadata } from "@pierre/diffs";
import { DEFAULT_PREFS } from "~/shared/server/wire";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import { hasAdjacentFile, listedOf, neighboursOf, ViewedService, type ViewedSlice } from "./viewed-service";

const file = (name: string) => ({ name }) as FileDiffMetadata;

function setUp(answer: (paths: string[], viewed: boolean, rev: string) => Promise<unknown> = async () => ({})) {
  const { manager, titles: toasts, buttons: undos } = fakeToasts();
  const store = new Store<ViewedSlice>({
    files: [file("a.ts"), file("package-lock.json"), file("b.ts"), file("c.ts")],
    current: 0,
    categories: { "package-lock.json": "generated" },
    prefs: { ...DEFAULT_PREFS, hideGenerated: true },
    viewed: new Set(["c.ts"]),
    changedSinceViewed: new Set(["c.ts"]),
    sinceViewed: null,
    data: null,
    rev: "r1",
    settingsOpen: false,
    settingsPage: "appearance",
  });
  const opened: number[] = [];
  const review = {
    openFile: (i: number) => {
      opened.push(i);
      store.set({ current: i });
    },
  };
  const viewed = new ViewedService(store, answer, new NotificationService(manager), review);
  return { viewed, store, opened, toasts, undos };
}

test("marking a file viewed opens the next unviewed one the list shows, skipping what it sets aside", () => {
  const { viewed, store, opened } = setUp();
  viewed.toggleCurrentFileViewed();
  expect(store.get().viewed.has("a.ts")).toBe(true);
  expect(opened).toEqual([2]); // not the lockfile, not the viewed c.ts
  viewed.toggleCurrentFileViewed(false);
  expect(store.get().viewed.has("b.ts")).toBe(true);
  expect(opened).toEqual([2]);
});

test("j and k step over files set aside, and marking a folder clears what changed since", async () => {
  const { viewed, store, opened, toasts } = setUp(async () => {
    throw new TypeError("Failed to fetch");
  });
  viewed.openAdjacentFile(1);
  expect(opened).toEqual([2]);
  viewed.openAdjacentFile(-1);
  expect(opened).toEqual([2, 0]);
  viewed.markViewed(["b.ts"], true);
  expect(store.get().viewed.has("b.ts")).toBe(true);
  await Promise.resolve();
  await Promise.resolve();
  expect(toasts).toEqual(["Couldn't save viewed state. Is nit still running?"]);
  expect(store.get().viewed.has("b.ts")).toBe(false); // nothing was saved
  viewed.markViewed(["c.ts"], true);
  expect(store.get().changedSinceViewed.size).toBe(0);
});

test("a refused mark says why; marking every shown file and clearing them all undo, in one save each", async () => {
  const saves: string[] = [];
  const { viewed, store, toasts, undos, opened } = setUp(async (paths, isViewed, rev) => {
    saves.push(`${isViewed ? "+" : "-"}${paths.join(",")}@${rev}`);
    if (paths.includes("b.ts") && paths.length === 1) throw new Error("b.ts changed since the page read it.");
  });
  viewed.markViewed(["b.ts"], true);
  await Promise.resolve();
  await Promise.resolve();
  expect(toasts.at(-1)).toBe("b.ts changed since the page read it.");
  expect(store.get().viewed.has("b.ts")).toBe(false);
  store.set({ viewed: new Set(["c.ts"]) });
  viewed.markShownViewed();
  expect([...store.get().viewed].sort()).toEqual(["a.ts", "b.ts", "c.ts"]); // not the lockfile set aside
  expect(saves.at(-1)).toBe("+a.ts,b.ts@r1");
  undos().at(-1)?.();
  expect([...store.get().viewed]).toEqual(["c.ts"]);
  viewed.clearViewed();
  expect(store.get().viewed.size).toBe(0);
  undos().at(-1)?.();
  expect([...store.get().viewed]).toEqual(["c.ts"]);
  // Changed since viewed: the only one is c.ts, from wherever the cursor is.
  store.set({ changedSinceViewed: new Set(["c.ts"]), current: 0 });
  viewed.openNextChanged();
  expect(opened.at(-1)).toBe(3);
});

test("the files made ready around one are those j and k open from it", () => {
  const { viewed, store, opened } = setUp();
  // package-lock.json, between a.ts and b.ts, is set aside.
  expect(neighboursOf(0, store.get())).toEqual([2, 3]);
  expect(neighboursOf(2, store.get())).toEqual([3, 0]);
  // The last one: j and v go round to the first that isn't viewed.
  store.set({ viewed: new Set(["b.ts"]) });
  expect(neighboursOf(3, store.get())).toEqual([0, 2]);
  store.set({ current: 2 });
  viewed.openAdjacentFile(1);
  store.set({ current: 2 });
  viewed.openAdjacentFile(-1);
  expect(opened).toEqual([3, 0]);
});

test("with viewed files hidden, k goes back to a viewed file, and j goes on past them", () => {
  const { viewed, store, opened } = setUp();
  store.set({ prefs: { ...store.get().prefs, hideViewed: true }, viewed: new Set(["a.ts", "b.ts"]), current: 3 });
  // b.ts and a.ts are viewed and hidden; the lockfile is still set aside for what it is.
  expect(neighboursOf(3, store.get())).toEqual([2]);
  viewed.openAdjacentFile(-1);
  viewed.openAdjacentFile(-1);
  expect(opened).toEqual([2, 0]);
  viewed.openAdjacentFile(1);
  expect(opened).toEqual([2, 0, 3]);
});

test("j and k go round the list's ends, and are off when no other file is there to stop at", async () => {
  const { viewed, store, opened } = setUp();
  store.set({ current: 3 });
  viewed.openAdjacentFile(1);
  expect(opened).toEqual([0]); // past the last, the first
  viewed.openAdjacentFile(-1);
  expect(opened).toEqual([0, 3]); // before the first, the last
  expect([hasAdjacentFile(store.get(), 1), hasAdjacentFile(store.get(), -1)]).toEqual([true, true]);
  // a.ts alone where j stops; k still goes back to the viewed b.ts and c.ts.
  store.set({ current: 0, viewed: new Set(["b.ts", "c.ts"]), prefs: { ...store.get().prefs, hideViewed: true } });
  expect([hasAdjacentFile(store.get(), 1), hasAdjacentFile(store.get(), -1)]).toEqual([false, true]);
  store.set({ files: [file("a.ts")], categories: {} });
  expect([hasAdjacentFile(store.get(), 1), hasAdjacentFile(store.get(), -1)]).toEqual([false, false]);
});

test("with the reading order on, j and k stop only at the files it holds, and are off when it holds only the open one", async () => {
  const { viewed, store, opened } = setUp();
  const guide = (files: string[]) => ({ guide: [{ files }] }) as unknown as ViewedSlice["data"];
  store.set({ prefs: { ...store.get().prefs, guided: true }, data: guide(["b.ts", "a.ts"]), current: 0 });
  expect([hasAdjacentFile(store.get(), 1), hasAdjacentFile(store.get(), -1)]).toEqual([true, true]);
  viewed.openAdjacentFile(1);
  expect(opened).toEqual([2]); // round to b.ts, the order's first; c.ts isn't in it
  store.set({ data: guide(["a.ts"]) });
  store.set({ current: 0 });
  expect([hasAdjacentFile(store.get(), 1), hasAdjacentFile(store.get(), -1)]).toEqual([false, false]);
});

test("the next file changed since you viewed it, when the open one is the only one, shows what changed there", () => {
  const { viewed, store, opened, toasts } = setUp();
  viewed.openNextChanged();
  expect(opened).toEqual([3]);
  // c.ts is open, and the only one.
  viewed.openNextChanged();
  expect(opened).toEqual([3]);
  expect(store.get().sinceViewed).toBe("c.ts");
  expect(toasts).toEqual([]);
});

test("GitHub refusing the marks says why and leads to its settings, and the marks stay", () => {
  const { viewed, store, toasts, undos } = setUp();
  viewed.sayRefused("Resource not accessible by personal access token");
  expect(toasts).toEqual(["GitHub didn't take your viewed files: Resource not accessible by personal access token"]);
  expect([...store.get().viewed]).toEqual(["c.ts"]);
  undos().at(-1)?.(); // the toast's button
  expect(store.get()).toMatchObject({
    settingsOpen: true,
    settingsPage: "plugins",
    settingsDrawer: "github",
  });
});

test("what the list shows is worked out once per change of what decides it, and keeps its identity", () => {
  const s = {
    files: [file("a.ts"), file("package-lock.json"), file("b.ts"), file("c.ts")],
    categories: { "package-lock.json": "generated" as const },
    prefs: { ...DEFAULT_PREFS, hideGenerated: true },
    viewed: new Set(["c.ts"]),
    changedSinceViewed: new Set(["c.ts", "package-lock.json"]),
  };
  const first = listedOf(s);
  // The viewed counts are of every file, the one set aside too.
  expect(first).toEqual({
    shown: ["a.ts", "b.ts", "c.ts"],
    hidden: 1,
    viewed: 1,
    changed: 2,
    firstChanged: 1,
  });
  // Another change of state (a cursor move) is the same answer, the same object.
  expect(listedOf({ ...s })).toBe(first);
  // A new viewed mark that changes nothing shown keeps the shown names' identity.
  const next = listedOf({ ...s, viewed: new Set(["c.ts", "a.ts"]) });
  expect(next).not.toBe(first);
  expect(next.shown).toBe(first.shown);
  expect(listedOf({ ...s, prefs: { ...s.prefs, hideViewed: true } }).shown).toEqual(["a.ts", "b.ts"]);
});
