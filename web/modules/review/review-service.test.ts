import { expect, test } from "bun:test";
import { QueryClient } from "@tanstack/react-query";
import { hashText } from "~/modules/diff/code-view";
import { Emitter } from "~/shared/lib/event";
import { noop } from "~/shared/lib/lifecycle";
import { fileQuery, symbolsQuery, tokenDiffQuery } from "~/shared/server/query";
import { DEFAULT_PREFS, type Draft, type ReviewData } from "~/shared/server/wire";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import type { IPreferencesService } from "~/shared/services/preferences-service";
import { Store } from "~/shared/state/service";
import { linesUp } from "./lines";
import { patchParts } from "./patch-files";
import type { ReviewApi, ReviewSlice } from "./review-service";
import { ReviewService } from "./review-service";

// Only the store's initial layout needed it; the theme tests in this run read their own.
const wait = (ms = 10) => new Promise((resolve) => setTimeout(resolve, ms));

function itemAt<T>(items: readonly T[], index: number): T {
  const item = items[index];
  if (item === undefined) throw new Error(`expected an item at ${index}`);
  return item;
}

const PATCH = `diff --git a/a.ts b/a.ts
--- a/a.ts
+++ b/a.ts
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
diff --git a/b.ts b/b.ts
--- a/b.ts
+++ b/b.ts
@@ -10,2 +10,2 @@
-ten
+TEN
 eleven
`;

const draft = (id: string, updatedAt: number, body = id): Draft =>
  ({ id, path: "a.ts", side: "additions", start: 2, end: 2, body, updatedAt, suggestion: null }) as unknown as Draft;

/** Each patch a review was answered with, by fingerprint: what its parts are fetched by. */
const patches = new Map<string, string>();

/** The review with this patch: sent with the file list, or (`big`) fetched apart. */
const reviewData = (patch: string, drafts: Draft[] = [], big = false): ReviewData => ({
  web: null,
  repo: "r",
  branch: "b",
  base: "main",
  baseAssumed: false,
  mergeBase: "x",
  files: patchParts(patch).map(({ text: _, ...file }) => file),
  patch: big ? null : patch,
  same: false,
  seen: 1,
  rev: patches.set(hashText(patch), patch) && hashText(patch),
  drafts,
  categories: {},
  viewed: [],
  changedSinceViewed: [],
  asks: [],
  guide: null,
  coreview: null,
});

function emptyState(): ReviewSlice {
  return {
    data: null,
    loading: [],
    error: null,
    files: [],
    current: 0,
    rev: "",
    cursor: null,
    quietCursor: null,
    anchor: null,
    editing: null,
    focused: null,
    fullFiles: new Set(),
    drafts: [],
    viewed: new Set(),
    changedSinceViewed: new Set(),
    categories: {},
    asks: [],
    stale: null,
    browse: null,
    peek: null,
    overlay: null,
    focusMode: false,
    searchOpen: false,
    view: "review",
    suggesting: null,
    prefs: { ...DEFAULT_PREFS },
    page: "files",
    sinceViewed: null,
  };
}

function setUp(answers: { review: () => Promise<ReviewData> }) {
  const store = new Store<ReviewSlice>(emptyState());
  const hiddenChanges = new Emitter<void>();
  const preferences = { onDidChangeHiddenChanges: hiddenChanges.event } as unknown as IPreferencesService;
  const asked: string[] = [];
  const api = {
    review: async (_hide: string[], have?: string, onStep?: (e: { start?: string; done?: string }) => void) => {
      if (onStep) {
        asked.push("steps");
        onStep({ start: "Reading the diff" });
        onStep({ done: "Reading the diff" });
        return answers.review();
      }
      asked.push(have ? `review have ${have}` : "review");
      const data = await answers.review();
      return data.rev === have ? { ...data, same: true, files: [], patch: null } : data;
    },
    reviewParts: async (rev: string, at: number[]) => {
      asked.push(`parts ${at}`);
      const parts = patchParts(patches.get(rev) ?? "");
      return at.map((i) => parts[i]?.text ?? null);
    },
    refresh: async () => ({}),
  } as unknown as ReviewApi;
  const unsaved = new Set<string>();
  const { manager, titles: toasts } = fakeToasts();
  const queries = new QueryClient();
  const review = new ReviewService(
    store,
    api,
    queries,
    new NotificationService(manager),
    preferences,
    { unsaved, deleted: new Set() },
    { loadPullRequest: async () => void asked.push("pull request") },
  );
  return { review, store, asked, hiddenChanges, unsaved, toasts, queries };
}

test("files marked while the review loads again keep their marks, whatever the answer says", async () => {
  let load = async () => ({ ...reviewData(PATCH), viewed: ["a.ts"], changedSinceViewed: ["b.ts"] });
  const { review, store } = setUp({ review: () => load() });
  await review.loadReview();
  load = async () => {
    // Marked in nit or on GitHub after the server read its marks.
    store.set({ viewed: new Set(["b.ts"]) });
    return { ...reviewData(PATCH), viewed: ["a.ts"], changedSinceViewed: ["b.ts"] };
  };
  await review.loadReview({ quiet: true });
  expect([...store.get().viewed]).toEqual(["b.ts"]);
  expect(store.get().changedSinceViewed.size).toBe(0);
  // Nothing marked meanwhile: the server's answer stands.
  load = async () => ({ ...reviewData(PATCH), viewed: [], changedSinceViewed: ["b.ts"] });
  await review.loadReview({ quiet: true });
  expect(store.get().viewed.size).toBe(0);
  expect([...store.get().changedSinceViewed]).toEqual(["b.ts"]);
});

/** Everything each file is drawn with, in already: one then opens at once, as it does once nit has prepared it. */
function readAhead({ store, queries }: Pick<ReturnType<typeof setUp>, "store" | "queries">) {
  const { files, rev } = store.get();
  for (const { name, prevName } of files) {
    queries.setQueryData(fileQuery(rev, name, prevName).queryKey, { old: null, new: null });
    queries.setQueryData(symbolsQuery(rev, name, prevName, true).queryKey, { old: null, new: null });
    queries.setQueryData(tokenDiffQuery(rev, name).queryKey, null);
  }
}

test("the first load runs once however often it is asked, reports its steps, and puts the cursor on the first change", async () => {
  const { review, store, asked } = setUp({ review: async () => reviewData(PATCH) });
  await Promise.all([review.loadReview(), review.loadReview()]);
  expect(asked).toEqual(["steps"]);
  const s = store.get();
  expect(s.files.map((f) => f.name)).toEqual(["a.ts", "b.ts"]);
  expect(s.loading.map((step) => [step.label, step.done])).toEqual([
    ["Reading the diff", true],
    ["Laying out 2 files", false],
  ]);
  expect(s.cursor).toEqual({ side: "deletions", line: 2 });
  await review.openFile(1);
  expect(store.get().cursor).toEqual({ side: "deletions", line: 10 });
  review.moveCursor(1, true);
  expect(review.getSelection()).toEqual({ side: "additions", start: 10, end: 10 });
  review.dispose();
});

test("an opened file's cursor isn't drawn until it moves, and a click on its own line draws it", async () => {
  const { review, store } = setUp({ review: async () => reviewData(PATCH) });
  await review.loadReview();
  const quiet = () => store.get().cursor === store.get().quietCursor;
  await review.openFile(1);
  expect(quiet()).toBe(true);
  review.moveCursor(1);
  expect(quiet()).toBe(false);
  const at = store.get().cursor as { side: "additions" | "deletions"; line: number };
  store.set({ quietCursor: at }); // a click elsewhere
  review.setSelection(at, at); // the same line number, clicked
  expect(quiet()).toBe(false);
  expect(store.get().cursor).toEqual(at);
  review.dispose();
});

test("a reload that answers after a newer one is dropped, and an unsaved local draft outlives it", async () => {
  let answer = 0;
  const gates: (() => void)[] = [];
  const { review, store, unsaved } = setUp({
    review: () => {
      const n = ++answer;
      return new Promise((resolve) =>
        gates.push(() => resolve({ ...reviewData(PATCH, n === 1 ? [] : [draft("x", 1, "old")]), repo: `answer ${n}` })),
      );
    },
  });
  const first = review.loadReview();
  gates.shift()?.();
  await first;
  store.set({ drafts: [draft("x", 5, "mine")] });
  unsaved.add("x");
  const older = review.loadReview();
  const newer = review.loadReview();
  const runGate = (i: number) => {
    const gate = gates[i];
    if (!gate) throw new Error(`expected gate ${i}`);
    gate();
  };
  runGate(1);
  await newer;
  runGate(0);
  await older;
  expect(store.get().data?.repo).toBe("answer 3");
  expect(store.get().drafts.map((d) => d.body)).toEqual(["mine"]);
  review.dispose();
});

test("a change to what the diff leaves out reads the review again", async () => {
  const { review, store, asked, hiddenChanges } = setUp({ review: async () => reviewData(PATCH) });
  await review.loadReview();
  hiddenChanges.fire();
  await wait();
  expect(asked).toEqual(["steps", `review have ${store.get().rev}`]);
  review.dispose();
  hiddenChanges.fire();
  await wait();
  expect(asked).toHaveLength(2);
});

test("a cursor made quiet stays where it is, undrawn, through a reload, and the comment being written stays open", async () => {
  const { review, store } = setUp({ review: async () => reviewData(PATCH) });
  await review.loadReview();
  review.moveCursor(1);
  // Esc quieted the line; a reply is being written when something reloads the review.
  const at = store.get().cursor;
  store.set({ quietCursor: at, editing: "reply-1" });
  await review.loadReview();
  expect(store.get().cursor).toBe(at);
  expect(store.get().quietCursor).toBe(at);
  expect(store.get().editing).toBe("reply-1");
  // A cursor on a line the file no longer shows waits on the nearest one, and the comment stays open.
  store.set({ cursor: { side: "additions", line: 9999 } });
  await review.loadReview();
  const last = store.get().cursor;
  expect(last?.line).not.toBe(9999);
  expect(store.get().quietCursor).toBe(last);
  review.moveCursor(1);
  expect(store.get().cursor?.line).toBe(last?.line as number); // no line further down
  expect(store.get().editing).toBe("reply-1");
  review.dispose();
});

test("a refresh whose reload fails says so and leaves the review marked out of date", async () => {
  let fails = false;
  const { review, store, toasts } = setUp({
    review: async () => {
      if (fails) throw new Error("nit stopped");
      return reviewData(PATCH);
    },
  });
  await review.loadReview();
  fails = true;
  store.set({ stale: { commits: 0, forcePushed: false, baseMoved: false, files: true, agent: [], seen: 1 } });
  await review.refreshFromCode();
  expect(store.get().stale).not.toBeNull();
  expect(toasts).toEqual(["Couldn't reload the review: nit stopped"]);
  fails = false;
  await review.refreshFromCode();
  expect(store.get().stale).toBeNull();
  review.dispose();
});

test("a refresh reads GitHub's comments again once the review is up to the code, so they sit on its lines", async () => {
  let fails = false;
  const { review, store, asked } = setUp({
    review: async () => {
      if (fails) throw new Error("nit stopped");
      return reviewData(PATCH);
    },
  });
  await review.loadReview();
  store.set({ stale: { commits: 1, forcePushed: false, baseMoved: false, files: true, agent: [], seen: 1 } });
  fails = true;
  await review.refreshFromCode();
  expect(asked).not.toContain("pull request");
  fails = false;
  await review.refreshFromCode();
  expect(asked.at(-1)).toBe("pull request");
  review.dispose();
});

test("n and p go on to the next file's first change and back to the previous file's last, round the review's ends", async () => {
  const three = `${PATCH}diff --git a/c.ts b/c.ts
--- a/c.ts
+++ b/c.ts
@@ -1,5 +1,5 @@
-one
+ONE
 two
 three
-four
+FOUR
 five
`;
  const { review, store, queries } = setUp({ review: async () => reviewData(three) });
  await review.loadReview();
  readAhead({ store, queries });
  const where = () => [store.get().current, store.get().cursor?.line];
  expect(where()).toEqual([0, 2]);
  review.jumpToChange(1);
  expect(where()).toEqual([1, 10]);
  review.jumpToChange(1);
  expect(where()).toEqual([2, 1]);
  review.jumpToChange(1);
  expect(where()).toEqual([2, 4]);
  review.jumpToChange(1); // the review's end: round to its start
  expect(where()).toEqual([0, 2]);
  review.jumpToChange(-1); // and back round to its last change
  expect(where()).toEqual([2, 4]);
  review.jumpToChange(-1);
  expect(where()).toEqual([2, 1]);
  review.jumpToChange(-1);
  expect(where()).toEqual([1, 10]);
  // A cursor made quiet is drawn again where it lands.
  store.set({ quietCursor: store.get().cursor });
  review.jumpToChange(-1);
  expect(where()).toEqual([0, 2]);
  expect(store.get().cursor).not.toBe(store.get().quietCursor);
  review.dispose();
});

test("a refresh asked for with nothing out of date and nothing changed says the review is up to date", async () => {
  let patch = PATCH;
  const { review, store, toasts } = setUp({ review: async () => reviewData(patch) });
  await review.loadReview();
  await review.refreshFromCode();
  expect(toasts).toEqual(["Already up to date"]);
  // Something changed: the diff shows it, and nothing is said.
  patch = PATCH.replace("TEN", "TEN!");
  await review.refreshFromCode();
  // Out of date: the bar that said so goes.
  store.set({ stale: { commits: 0, forcePushed: false, baseMoved: false, files: true, agent: [], seen: 1 } });
  await review.refreshFromCode();
  expect(toasts).toEqual(["Already up to date"]);
  review.dispose();
});

test("a reload no one asked for fails quietly, marks the review out of date, and clears the mark once it works", async () => {
  let fails = false;
  const { review, store, toasts } = setUp({
    review: async () => {
      if (fails) throw new Error("nit stopped");
      return reviewData(PATCH);
    },
  });
  await review.loadReview();
  fails = true;
  await review.loadReview({ quiet: true });
  expect(toasts).toEqual([]);
  expect(store.get().stale).not.toBeNull();
  fails = false;
  await review.loadReview({ quiet: true });
  expect(store.get().stale).toBeNull();
  review.dispose();
});

test("a big patch shows its first file from its part, opens another once its part is in, and asks for no other", async () => {
  const big = `${PATCH}diff --git a/c.ts b/c.ts
--- a/c.ts
+++ b/c.ts
@@ -5,2 +5,2 @@
 five
-six
+SIX
`;
  const { review, store, asked } = setUp({ review: async () => reviewData(big, [], true) });
  await review.loadReview();
  // The first file and the next, from their parts; the rest isn't asked for.
  expect(asked).toEqual(["steps", "parts 0,1"]);
  expect(store.get().cursor).toEqual({ side: "deletions", line: 2 });
  review.openFile(2);
  // The first stays while its part is on its way: the pane is never empty between the two.
  expect(store.get().current).toBe(0);
  await wait();
  expect(asked.at(-1)).toBe("parts 2");
  expect(store.get().current).toBe(2);
  expect(store.get().cursor).toEqual({ side: "deletions", line: 6 });
  expect(itemAt(store.get().files, 2).hunks).toHaveLength(1);
  expect(asked.filter((a) => a.startsWith("parts"))).toEqual(["parts 0,1", "parts 2"]);
});

test("p from a big patch's first change goes round to the last file, though its part isn't in yet", async () => {
  const big = `${PATCH}diff --git a/c.ts b/c.ts
--- a/c.ts
+++ b/c.ts
@@ -5,2 +5,2 @@
 five
-six
+SIX
`;
  const { review, store } = setUp({
    review: async () => reviewData(big, [], true),
  });
  await review.loadReview();
  expect(itemAt(store.get().files, 2).hunks).toHaveLength(0); // only its header so far
  review.jumpToChange(-1);
  await wait();
  expect(store.get().current).toBe(2);
  expect(store.get().cursor).toEqual({ side: "deletions", line: 6 });
});

test("a file still on its way doesn't open over the one you went to meanwhile", async () => {
  const big = `${PATCH}diff --git a/c.ts b/c.ts
--- a/c.ts
+++ b/c.ts
@@ -5,2 +5,2 @@
 five
-six
+SIX
`;
  const { review, store } = setUp({
    review: async () => reviewData(big, [], true),
  });
  await review.loadReview();
  review.openFile(2); // its part is on its way
  review.openFile(0); // back, before it came
  await wait();
  expect(store.get().current).toBe(0);
});

test("the next change lets go of a comment, and opening a file leaves what an AI pass changed", async () => {
  const { review, store } = setUp({ review: async () => reviewData(PATCH, [draft("x", 1)]) });
  await review.loadReview();
  store.set({ focused: "x", cursor: { side: "additions", line: 1 } });
  review.jumpToChange(1);
  expect(store.get().focused).toBeNull();
  // j, the file list or the palette from there, the same file too.
  for (const index of [1, 1]) {
    store.set({ view: "agent" });
    await review.openFile(index);
    expect(store.get().view).toBe("review");
    expect(store.get().current).toBe(index);
  }
});

test("a file with a hidden change stays at its hunks, shows whole with it, and folds back to hidden", async () => {
  const lines = (n: number) => Array.from({ length: n }, (_, i) => `l${i + 1}`);
  const before = [...lines(30), "call(a, b);", ...lines(30).map((l) => `t${l}`)];
  const after = ["L1", ...lines(30).slice(1), "call(", "  a,", "  b,", ");", ...lines(30).map((l) => `t${l}`)];
  // As nit sends it with line breaks hidden: the hunk of the reflowed call is cut.
  const patch = `diff --git a/a.ts b/a.ts
--- a/a.ts
+++ b/a.ts
@@ -1,4 +1,4 @@
-l1
+L1
 l2
 l3
 l4
`;
  const { review, store, queries } = setUp({ review: async () => reviewData(patch) });
  const contents = { old: `${before.join("\n")}\n`, new: `${after.join("\n")}\n` };
  queries.setQueryData(["file", hashText(patch), "a.ts", ""], contents);
  await review.loadReview();
  const file = () => itemAt(store.get().files, 0);
  await review.hydrateFile(0);
  // Its sides don't line up past the hunk: Pierre would throw drawing the rest.
  expect([file().isPartial, file().hunks.length]).toEqual([true, 1]);
  await review.showWholeFile("a.ts", true);
  expect([file().isPartial, file().hunks.length]).toEqual([false, 2]);
  expect(linesUp(file())).toBe(true);
  await review.showWholeFile("a.ts", false);
  expect([file().isPartial, file().hunks.length]).toEqual([true, 1]);
});

test("a file whose sides line up around its hunks is filled in from its text", async () => {
  const patch = `diff --git a/a.ts b/a.ts
--- a/a.ts
+++ b/a.ts
@@ -2,0 +3,1 @@
+new
@@ -5,1 +5,0 @@
-five
`;
  const { review, store, queries } = setUp({ review: async () => reviewData(patch) });
  queries.setQueryData(["file", hashText(patch), "a.ts", ""], {
    old: "one\ntwo\nthree\nfour\nfive\nsix\n",
    new: "one\ntwo\nnew\nthree\nfour\nsix\n",
  });
  await review.loadReview();
  await review.hydrateFile(0);
  const file = itemAt(store.get().files, 0);
  expect([file.isPartial, linesUp(file)]).toEqual([false, true]);
  // Expanding a separator leaves the whole-file toggle off.
  review.setSelection({ side: "additions", line: 5 }, { side: "additions", line: 4 });
  expect(review.getSelection()).toEqual({ side: "additions", start: 4, end: 5 });
});

test("reading through 2,000 files keeps only the files around you filled in with their text", async () => {
  const n = 2_000;
  const patch = Array.from(
    { length: n },
    (_, i) => `diff --git a/f${i}.ts b/f${i}.ts
--- a/f${i}.ts
+++ b/f${i}.ts
@@ -2,0 +3,1 @@
+new
@@ -5,1 +5,0 @@
-five
`,
  ).join("");
  const { review, store, queries } = setUp({ review: async () => reviewData(patch) });
  for (let i = 0; i < n; i++)
    queries.setQueryData(["file", hashText(patch), `f${i}.ts`, ""], {
      old: "one\ntwo\nthree\nfour\nfive\nsix\n",
      new: "one\ntwo\nnew\nthree\nfour\nsix\n",
    });
  await review.loadReview();
  for (let i = 0; i < n; i++) {
    await review.openFile(i);
    if (i % 100 === 0) await review.showWholeFile(itemAt(store.get().files, i).name, true);
  }
  await new Promise((done) => setTimeout(done, 0));
  const files = store.get().files;
  expect(itemAt(files, n - 1).isPartial).toBe(false);
  expect(files.filter((f) => !f.isPartial).length).toBeLessThanOrEqual(5);
  expect(itemAt(files, 100).isPartial).toBe(true);
  await review.openFile(100);
  expect(store.get().fullFiles.has(itemAt(files, 100).name)).toBe(true);
  expect(itemAt(store.get().files, 100).isPartial).toBe(false);
});

test("a file left before its text is in is folded back once you move on", async () => {
  const n = 10;
  const patch = Array.from(
    { length: n },
    (_, i) => `diff --git a/f${i}.ts b/f${i}.ts
--- a/f${i}.ts
+++ b/f${i}.ts
@@ -2,0 +3,1 @@
+new
@@ -5,1 +5,0 @@
-five
`,
  ).join("");
  const text = { old: "one\ntwo\nthree\nfour\nfive\nsix\n", new: "one\ntwo\nnew\nthree\nfour\nsix\n" };
  const { review, store, queries } = setUp({ review: async () => reviewData(patch) });
  const rev = hashText(patch);
  for (let i = 0; i < n; i++) if (i !== 5) queries.setQueryData(fileQuery(rev, `f${i}.ts`).queryKey, text);
  const slow = Promise.withResolvers<typeof text>();
  void queries.query({ ...fileQuery(rev, "f5.ts"), queryFn: () => slow.promise });
  await review.loadReview();
  await review.openFile(5);
  await review.openFile(9); // away before f5's text is in
  slow.resolve(text);
  await wait();
  await review.openFile(0);
  await wait();
  expect(itemAt(store.get().files, 5).isPartial).toBe(true);
  review.dispose();
});

test("a file clicked while a reload waits for the open one's part stays open", async () => {
  const big = (word: string) => `${PATCH}diff --git a/c.ts b/c.ts
--- a/c.ts
+++ b/c.ts
@@ -5,2 +5,2 @@
 five
-six
+${word}
`;
  let word = "SIX";
  const { review, store } = setUp({
    review: async () => reviewData(big(word), [], true),
  });
  await review.loadReview();
  word = "SEVEN";
  const reload = review.loadReview({ quiet: true });
  await Promise.resolve();
  await Promise.resolve(); // the new list is in, and the open file's part is asked for
  review.openFile(2);
  await reload;
  await wait();
  expect(itemAt(store.get().files, store.get().current).name).toBe("c.ts");
  expect(itemAt(store.get().files, 2).additionLines.join("")).toContain("SEVEN");
});

test("coming back to an unchanged review says which patch the page has, and keeps its files", async () => {
  const { review, store, asked } = setUp({ review: async () => reviewData(PATCH) });
  await review.loadReview();
  const { files, rev } = store.get();
  await review.loadReview({ quiet: true });
  expect(asked.at(-1)).toBe(`review have ${rev}`);
  expect(store.get().files).toEqual(files);
  expect(store.get().data?.files).toHaveLength(2);
});

/** a.ts of `PATCH` with twenty more lines below its change. */
const LONG = { old: `one\ntwo\nthree\n${"more\n".repeat(20)}`, new: `one\nTWO\nthree\n${"more\n".repeat(20)}` };

/** Answers what a file is drawn with, so nothing is fetched. */
function answerFor(queries: QueryClient, rev: string, name: string, text = LONG) {
  queries.setDefaultOptions({ queries: { staleTime: Number.POSITIVE_INFINITY, retry: false } });
  queries.setQueryData(fileQuery(rev, name).queryKey, text);
}

test("the first draw is of the place in the page's address: its file, whole when the line is folded away", async () => {
  const data = reviewData(PATCH);
  const { review, store, queries } = setUp({ review: async () => data });
  answerFor(queries, data.rev, "a.ts");
  const drawn: { open: string | undefined; isWhole: boolean }[] = [];
  const watching = store.onDidChange(() => {
    const s = store.get();
    if (s.data) drawn.push({ open: s.files[s.current]?.name, isWhole: s.fullFiles.has("a.ts") });
  });
  await review.loadReview({ at: { path: "a.ts", line: 15, side: "additions", isWhole: false } });
  expect(drawn[0]).toEqual({ open: "a.ts", isWhole: true });
  watching.dispose();
  review.dispose();
});

test("a line on screen leaves its file folded, and a comment on a folded one opens it whole at once", async () => {
  for (const { end, isWhole } of [
    { end: 2, isWhole: false },
    { end: 15, isWhole: true },
  ]) {
    const data = reviewData(PATCH, [{ ...draft("d", 1), start: end, end }]);
    const { review, store, queries } = setUp({ review: async () => data });
    answerFor(queries, data.rev, "a.ts");
    const first: boolean[] = [];
    const watching = store.onDidChange(() => store.get().data && first.push(store.get().fullFiles.has("a.ts")));
    await review.loadReview({ at: { path: "a.ts", line: 2, side: "additions", isWhole: false } });
    expect(first[0]).toBe(isWhole);
    watching.dispose();
    review.dispose();
  }
});

test("a review whose file is slow to read is drawn without it, after a moment", async () => {
  const data = reviewData(PATCH);
  const { review, store } = setUp({ review: async () => data });
  const startedAt = performance.now();
  await review.loadReview({ beside: new Promise(noop) });
  expect(performance.now() - startedAt).toBeLessThan(2_000);
  expect(store.get().files).toHaveLength(2);
  review.dispose();
});

test("the file on screen stays until the one opened can be drawn whole, or a moment has passed", async () => {
  const { review, store, queries } = setUp({ review: async () => reviewData(PATCH) });
  await review.loadReview();
  const { rev } = store.get();
  const tokens = Promise.withResolvers<null>();
  queries.setQueryDefaults(tokenDiffQuery(rev, "b.ts").queryKey, { retry: false });
  await wait(); // what was asked ahead has failed: nothing answers here
  void queries.query({ ...tokenDiffQuery(rev, "b.ts"), queryFn: () => tokens.promise });
  const opening = review.openFile(1);
  await wait();
  expect(store.get().current).toBe(0);
  tokens.resolve(null);
  await opening;
  expect(store.get().current).toBe(1);
  review.dispose();
});

test("a file still waited on doesn't open over where you went meanwhile", async () => {
  const { review, store } = setUp({ review: async () => reviewData(PATCH) });
  await review.loadReview();
  const opening = review.openFile(1);
  expect(opening).toBeInstanceOf(Promise);
  store.set({ page: "commits" }); // to the commits
  await opening;
  expect(store.get().current).toBe(0);
  expect(store.get().page).toBe("commits");
  review.dispose();
});

test("a big review lets go of a file's part when it folds back, and asks for it again on return", async () => {
  const n = 8;
  const patch = Array.from(
    { length: n },
    (_, i) => `diff --git a/f${i}.ts b/f${i}.ts
--- a/f${i}.ts
+++ b/f${i}.ts
@@ -1 +1 @@
-old${i}
+new${i}
`,
  ).join("");
  const { review, store, asked } = setUp({ review: async () => reviewData(patch, [], true) });
  await review.loadReview();
  expect(asked.filter((a) => a.startsWith("parts"))).toEqual(["parts 0,1"]);
  await review.openFile(5);
  expect(itemAt(store.get().files, 5).hunks).toHaveLength(1);
  await review.openFile(0);
  // f0 was folded back and its part released, so opening it again asks for that part again.
  expect(asked.filter((a) => a.startsWith("parts"))).toEqual(["parts 0,1", "parts 5,6", "parts 0,1"]);
  expect(itemAt(store.get().files, 0).hunks).toHaveLength(1);
  review.dispose();
});
