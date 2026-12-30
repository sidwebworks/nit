import { expect, test } from "bun:test";
import type { FileDiffMetadata } from "@pierre/diffs";
import { noop } from "~/shared/lib/lifecycle";
import type { Kept } from "~/shared/lib/storage";
import { onTestClock, wait } from "~/shared/lib/test-clock";
import type { Draft } from "~/shared/server/wire";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import { NOTHING_POSTED } from "~/shared/state/state";
import { hasDraftToGoTo, orderFindings } from "./drafts";
import { type DraftsApi, DraftsService, type DraftsSlice } from "./drafts-service";

onTestClock();

function fakeBackups() {
  const items = new Map<string, string>();
  const backups: Kept = {
    read: (key) => items.get(key) ?? null,
    keep: (key, value) => void (value === null ? items.delete(key) : items.set(key, value)),
    keys: () => [...items.keys()],
  };
  return { backups, items };
}

function setUp(saveDraft: (d: Draft) => Promise<unknown>, more: Partial<DraftsApi> = {}) {
  const store = new Store<DraftsSlice>({
    drafts: [],
    answering: null,
    editing: null,
    suggesting: null,
    focused: null,
    shown: null,
    post: NOTHING_POSTED,
    saving: {},
    cursor: { side: "additions", line: 3 },
    anchor: null,
    peek: null,
    fullFiles: new Set(),
    files: [{ name: "a.ts", isPartial: true } as FileDiffMetadata],
    current: 0,
    settingsOpen: false,
    beside: null,
    page: "files",
    narrow: false,
    data: { repo: "r", branch: "b" } as DraftsSlice["data"],
    github: null,
  });
  const sent: string[] = [];
  const api = {
    saveDraft: async (d: Draft) => {
      sent.push(d.body);
      return saveDraft(d);
    },
    deleteDraft: async () => ({}),
    applySuggestion: async () => ({}),
    ...more,
  } as unknown as DraftsApi;
  const review = {
    getSelection: () => ({ side: "additions" as const, start: 3, end: 3 }),
    getFileContents: async () => ({ old: null, new: "one\ntwo\nthree\n" }),
    loadReview: async () => {},
    openFile: (index: number) => store.set({ current: index }),
  };
  const inFlight = { unsaved: new Set<string>(), deleted: new Set<string>() };
  const { backups, items } = fakeBackups();
  const { manager, toasts } = fakeToasts();
  const drafts = new DraftsService(store, api, review, new NotificationService(manager), inFlight, backups);
  return { drafts, store, sent, inFlight, items, review, toasts };
}

test("a comment on an individually expanded line keeps its composer in the open file", () => {
  const { drafts, store } = setUp(async () => ({}));
  const file = { name: "a.ts", isPartial: false, hunks: [], additionLines: ["one\n", "two\n", "three\n", "four"] };
  store.set({ files: [file as unknown as FileDiffMetadata] });
  drafts.startComment();
  expect(store.get().fullFiles.has("a.ts")).toBe(true);
  expect(store.get().drafts[0]).toMatchObject({ id: store.get().editing, start: 3, end: 3, anchor: ["three"] });
});

test("a partial file keeps only the selected lines through an unterminated last line", async () => {
  const { drafts, store, review } = setUp(async () => ({}));
  review.getSelection = () => ({ side: "additions", start: 2, end: 3 });
  review.getFileContents = async () => ({ old: null, new: "one\ntwo\nthree" });
  drafts.startComment();
  await wait(10);
  expect(store.get().drafts[0]?.anchor).toEqual(["two", "three"]);
});

test("a comment's edits send one save after the pause, kept in storage until the server has it", async () => {
  const { drafts, store, sent, inFlight, items } = setUp(async () => ({}));
  drafts.startComment();
  const id = store.get().editing as string;
  await wait(10);
  expect(store.get().drafts[0]?.anchor).toEqual(["three"]);
  drafts.updateDraft(id, { body: "a" });
  drafts.updateDraft(id, { body: "ab" });
  expect(inFlight.unsaved.has(id)).toBe(true);
  expect(items.size).toBe(1);
  await wait(350);
  expect(sent).toEqual(["ab"]);
  expect(inFlight.unsaved.has(id)).toBe(false);
  expect(items.size).toBe(0);
  drafts.dispose();
});

test("a newer edit stops the last version's retries, and an empty draft goes when the composer closes", async () => {
  let isDown = true;
  const { drafts, store, sent } = setUp(async () => {
    if (isDown) throw new Error("down");
  });
  drafts.startFileComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "x" });
  await wait(350);
  expect(store.get().saving[id]).toBe("error");
  drafts.updateDraft(id, { body: "xy" });
  isDown = false;
  await wait(350);
  expect(sent).toEqual(["x", "xy"]);
  expect(store.get().saving[id]).toBeUndefined();
  drafts.startReply("nope"); // no such thread: nothing happens
  drafts.updateDraft(id, { body: " " });
  drafts.finishEditing();
  expect(store.get().drafts).toEqual([]);
  drafts.dispose();
});

test("a draft replaced whole is saved at once and is then no longer waiting to be", async () => {
  const { drafts, store, sent, inFlight, items } = setUp(async () => ({}));
  drafts.startFileComment();
  const id = store.get().editing as string;
  // Proposed a while ago: its time is not now's.
  const proposed = { ...store.get().drafts[0], body: "from AI", proposal: {}, updatedAt: 1 } as Draft;
  store.set({ drafts: [proposed] });
  drafts.replaceDraft({ ...proposed, proposal: null });
  await wait(20);
  expect(sent).toEqual(["from AI"]);
  // Saved: the server has it, so it isn't kept as unsaved, nor in the browser's backup.
  expect(inFlight.unsaved.has(id)).toBe(false);
  expect(items.size).toBe(0);
  drafts.dispose();
});

test("an AI finding is yours once you change its words, and the finding again when you take that back", () => {
  const { drafts, store } = setUp(async () => ({}));
  const finding = { id: "p", path: "a.ts", body: "from AI", suggestion: null, proposal: { severity: "nit" } } as Draft;
  const now = () => store.get().drafts[0];
  const open = () => {
    store.set({ drafts: [finding] });
    drafts.editDraft("p");
    expect(store.get().editing).toBe("p");
  };

  // Opened and closed, or opened and discarded: nothing of it is yours.
  open();
  expect(now()?.proposal).toEqual(finding.proposal);
  drafts.finishEditing();
  expect(now()?.proposal).toEqual(finding.proposal);
  open();
  drafts.discardEditing("p");
  expect(now()?.proposal).toEqual(finding.proposal);
  expect(store.get().editing).toBeNull();

  // Changed: yours. Discarded, or typed back as it was, or emptied: the finding, in its own words.
  for (const takeBack of [
    () => drafts.discardEditing("p"),
    () => {
      drafts.updateDraft("p", { body: "from AI" });
      drafts.finishEditing();
    },
    () => {
      drafts.updateDraft("p", { body: " " });
      drafts.finishEditing(true);
    },
  ]) {
    open();
    drafts.updateDraft("p", { body: "from me" });
    expect(now()?.proposal).toBeNull();
    takeBack();
    expect(now()).toMatchObject({ body: "from AI", proposal: finding.proposal });
    expect(store.get().editing).toBeNull();
  }

  // Changed and closed stays yours; kept as it is, by the button that adds it, it is yours too.
  open();
  drafts.updateDraft("p", { body: "from me" });
  drafts.finishEditing();
  expect(now()).toMatchObject({ body: "from me", proposal: null });
  open();
  drafts.finishEditing(true);
  expect(now()).toMatchObject({ body: "from AI", proposal: null });

  // Your own comment is deleted by Discard, as before.
  drafts.editDraft("p");
  drafts.discardEditing("p");
  expect(store.get().drafts).toEqual([]);
  drafts.dispose();
});

test("a changed finding's original is kept while it is there, and forgotten once a reload drops it", () => {
  const { drafts, store } = setUp(async () => ({}));
  const finding = { id: "p", path: "a.ts", body: "from AI", suggestion: null, proposal: { severity: "nit" } } as Draft;
  store.set({ drafts: [finding] });
  drafts.editDraft("p");
  drafts.updateDraft("p", { body: "from me" });
  // A reload that still has the draft keeps the finding to take the change back.
  store.set({ drafts: [...store.get().drafts] });
  drafts.discardEditing("p");
  expect(store.get().drafts[0]).toMatchObject({ body: "from AI", proposal: finding.proposal });

  // Changed again, then a reload drops the draft: the old finding is forgotten.
  drafts.editDraft("p");
  drafts.updateDraft("p", { body: "from me" });
  store.set({ drafts: [] });
  const empty = { ...finding, body: "", proposal: null, updatedAt: 2 } as Draft;
  store.set({ drafts: [empty] });
  drafts.editDraft("p");
  drafts.finishEditing();
  expect(store.get().drafts).toEqual([]);
  drafts.dispose();
});

test("a review posts the comments on screen, each saved first as it stands", async () => {
  const { drafts, store, sent } = setUp(async () => ({}));
  drafts.startFileComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "typed a moment ago" });
  // AI's proposal isn't yours until accepted, and an empty comment says nothing.
  const proposed = { ...store.get().drafts[0], id: "p", start: 2, end: 2, body: "from AI", proposal: {} } as Draft;
  const empty = { ...proposed, id: "e", start: 4, end: 4, body: " ", proposal: null } as Draft;
  store.set((s) => ({ drafts: [...s.drafts, proposed, empty] }));
  expect(await drafts.readyToPost()).toEqual([id]);
  expect(sent).toEqual(["typed a moment ago"]);
  await wait(350);
  expect(sent).toEqual(["typed a moment ago"]); // not saved a second time after the pause
  drafts.dispose();
});

test("nothing posts while a comment can't be saved", async () => {
  const { drafts, store } = setUp(async () => {
    throw new Error("down");
  });
  drafts.startFileComment();
  drafts.updateDraft(store.get().editing as string, { body: "x" });
  await expect(drafts.readyToPost()).rejects.toThrow();
  drafts.dispose();
});

test("a backup newer than the server's copy comes back and is saved; an older one is dropped", async () => {
  const { drafts, store, sent, items } = setUp(async () => ({}));
  const newer = {
    id: "n",
    path: "a.ts",
    side: "additions",
    start: 1,
    end: 1,
    body: "newer",
    suggestion: null,
    anchor: [],
    replyTo: null,
    proposal: null,
    replies: [],
    createdAt: 1,
    updatedAt: 9,
  } as Draft;
  const older = { ...newer, id: "o", body: "older", updatedAt: 1 };
  store.set({ drafts: [{ ...older, body: "server copy", updatedAt: 5 }] });
  items.set("nit.draft.r:b.n", JSON.stringify(newer));
  items.set("nit.draft.r:b.o", JSON.stringify(older));
  items.set("nit.draft.r:b.broken", "{");
  drafts.restoreBackups();
  expect(
    store
      .get()
      .drafts.map((d) => d.body)
      .sort(),
  ).toEqual(["newer", "server copy"]);
  expect(items.has("nit.draft.r:b.o")).toBe(false);
  await wait(50);
  expect(sent).toEqual(["newer"]);
  drafts.dispose();
});

test("an applied suggestion is no longer a draft, here or in storage", async () => {
  const { drafts, store, inFlight, items } = setUp(async () => ({}));
  drafts.startComment();
  const id = store.get().editing as string;
  await wait(10);
  drafts.updateDraft(id, { body: "use this", suggestion: "THREE" });
  await drafts.applySuggestion(id);
  expect(store.get().drafts).toEqual([]);
  expect(inFlight.unsaved.has(id)).toBe(false);
  expect(items.size).toBe(0);
  drafts.dispose();
});

test("a comment deleted while its save is on the way is deleted after that save lands", async () => {
  const landed = Promise.withResolvers<unknown>();
  const order: string[] = [];
  const { drafts, store } = setUp(() => landed.promise, {
    deleteDraft: async () => void order.push("delete"),
  } as never);
  drafts.startFileComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "x" });
  await wait(350);
  drafts.removeDraft(id, false);
  await wait(10);
  expect(order).toEqual([]);
  order.push("save");
  landed.resolve({});
  await wait(10);
  expect(order).toEqual(["save", "delete"]);
  drafts.dispose();
});

test("a dismissed finding is kept and folded, the next that waits takes the focus, and it can come back", async () => {
  const { drafts, store, sent } = setUp(async () => ({}));
  const finding = (id: string, start: number, proposal: object) =>
    ({
      id,
      path: "a.ts",
      side: "additions",
      start,
      end: start,
      body: id,
      suggestion: null,
      proposal,
    }) as unknown as Draft;
  store.set({
    drafts: [
      finding("nit", 1, { severity: "nit", verdict: "CONFIRMED" }),
      finding("unsure", 2, { severity: "important", verdict: "PLAUSIBLE" }),
      finding("bug", 9, { severity: "important", verdict: "CONFIRMED" }),
      { id: "mine", path: "a.ts", side: "additions", start: 5, end: 5, body: "mine", suggestion: null } as Draft,
    ],
  });
  // What matters most first, the confirmed before the unverified, whatever their lines.
  expect(orderFindings(store.get()).map((d) => d.id)).toEqual(["bug", "unsure", "nit"]);
  drafts.focusAdjacentFinding(1);
  expect(store.get().focused).toBe("bug");
  // Deleting a finding dismisses it: it stays, flagged, and the walk moves on.
  drafts.removeDraft("bug");
  expect(store.get().drafts.find((d) => d.id === "bug")?.proposal?.dismissed).toBe(true);
  expect(store.get().focused).toBe("unsure");
  expect(sent).toEqual(["bug"]);
  expect(orderFindings(store.get()).map((d) => d.id)).toEqual(["unsure", "nit"]);
  // The walk through every comment passes the fold too.
  store.set({ focused: "mine" });
  drafts.focusAdjacentDraft(1);
  expect(store.get().focused).toBe("nit");
  // Why it was dismissed, said after: kept on the fold, and gone once it waits again.
  drafts.sayWhyDismissed("bug", "wrong");
  expect(store.get().drafts.find((d) => d.id === "bug")?.proposal?.reason).toBe("wrong");
  drafts.sayWhyDismissed("bug", null);
  expect(store.get().drafts.find((d) => d.id === "bug")?.proposal).not.toHaveProperty("reason");
  drafts.sayWhyDismissed("bug", "noise");
  drafts.sayWhyDismissed("nit", "wrong");
  expect(store.get().drafts.find((d) => d.id === "nit")?.proposal?.reason).toBeUndefined();
  drafts.restoreFinding("bug");
  const restored = store.get().drafts.find((d) => d.id === "bug")?.proposal;
  expect(restored?.dismissed).toBe(false);
  expect(restored).not.toHaveProperty("reason");
  expect(store.get().focused).toBe("bug");
  drafts.dispose();
});

test("an agent's comments join the drafts as they arrive, once, and aren't saved again", async () => {
  const { drafts, store, sent } = setUp(async () => ({}));
  drafts.startComment();
  const mine = store.get().editing as string;
  const first = store.get().drafts[0];
  if (!first) throw new Error("expected the comment just started");
  const arrived = { ...first, id: "agent", body: "question: why?", proposal: null };
  drafts.addArrived([arrived]);
  drafts.addArrived([arrived]);
  expect(store.get().drafts.map((d) => d.id)).toEqual([mine, "agent"]);
  expect(store.get().editing).toBe(mine);
  expect(sent).toEqual([]);
  drafts.dispose();
});

test("your agent's answer joins the comment's thread and leaves the words you are typing", async () => {
  const { drafts, store } = setUp(async () => ({}));
  drafts.startComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "read it once?" });
  const first = store.get().drafts[0];
  if (!first) throw new Error("expected the comment just started");
  const answered = {
    ...first,
    body: "an older copy",
    replies: [{ from: "agent" as const, body: "Read once now.", at: 2 }],
  };
  drafts.addArrived([answered]);
  const [shown] = store.get().drafts;
  if (!shown) throw new Error("expected the comment to remain");
  expect(shown.body).toBe("read it once?");
  expect(shown.replies?.map((r) => r.body)).toEqual(["Read once now."]);
  drafts.dispose();
});

test("your answer to your agent goes into the thread, and one nit didn't take keeps the box open", async () => {
  let isDown = true;
  const { drafts, store } = setUp(async () => ({}), {
    answerAgent: async (id: string, body: string) => {
      if (isDown) throw new Error("down");
      const d = store.get().drafts.find((x) => x.id === id) as Draft;
      return { ...d, replies: [...(d.replies ?? []), { from: "you" as const, body, at: 3 }] };
    },
  });
  drafts.startComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "read it once?" });
  drafts.finishEditing(true);
  store.set({ answering: id });
  await expect(drafts.answerAgent(id, "And the test?")).rejects.toThrow("down");
  expect(store.get().answering).toBe(id);
  isDown = false;
  await drafts.answerAgent(id, "And the test?");
  expect(store.get().answering).toBeNull();
  expect(
    store
      .get()
      .drafts.find((d) => d.id === id)
      ?.replies?.map((r) => r.from),
  ).toEqual(["you"]);
  drafts.dispose();
});

test("a comment is being written until it is closed with its last words saved", async () => {
  let isDown = false;
  const { drafts, store } = setUp(async () => {
    if (isDown) throw new Error("down");
    return {};
  });
  const said: string[][] = [];
  const telling = drafts.tellWriting((ids) => said.push(ids));
  expect(said).toEqual([]);
  drafts.startComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "Name this" });
  await wait(350);
  // Saved as you type, and still open.
  expect(said).toEqual([[id]]);
  isDown = true;
  drafts.updateDraft(id, { body: "Name this for what it holds" });
  drafts.finishEditing(true);
  await wait(350);
  // The server has only the first words: it isn't done yet.
  expect(said).toEqual([[id]]);
  isDown = false;
  await drafts.readyToPost();
  expect(said).toEqual([[id], []]);
  // Opened again to change, it is being written again.
  drafts.editDraft(id);
  expect(said.at(-1)).toEqual([id]);
  telling.dispose();
  drafts.finishEditing(true);
  expect(said.length).toBe(3);
  drafts.dispose();
});

test("a comment shows in its file once that file is open, wherever you were", async () => {
  const { drafts, store, review } = setUp(async () => ({}));
  drafts.startComment();
  const first = store.get().drafts[0];
  if (!first) throw new Error("expected the comment just started");
  const there = { ...first, id: "there", path: "b.ts", side: "deletions" as const, start: 8, end: 9, body: "x" };
  store.set({
    drafts: [first, there],
    files: [{ name: "a.ts" }, { name: "b.ts" }] as FileDiffMetadata[],
    page: "overview",
    editing: null,
  });
  // Its part of a big patch is still on its way: opening it resets the cursor when it comes.
  let arrive = noop;
  review.openFile = (index: number) =>
    new Promise<void>((resolve) => {
      arrive = () => {
        store.set({ current: index, cursor: { side: "additions", line: 1 }, focused: null });
        resolve();
      };
    });
  drafts.focusDraft("there");
  expect(store.get().page).toBe("files");
  arrive();
  await wait(0);
  expect(store.get().current).toBe(1);
  expect(store.get().focused).toBe("there");
  expect(store.get().cursor).toEqual({ side: "deletions", line: 9 });
  drafts.dispose();
});

test("a comment put back shows where it is, not where you went meanwhile", async () => {
  const { drafts, store, toasts } = setUp(async () => ({}));
  drafts.startComment();
  const first = store.get().drafts[0];
  if (!first) throw new Error("expected the comment just started");
  const mine = { ...first, body: "keep" };
  store.set({ drafts: [mine], files: [{ name: "a.ts" }, { name: "b.ts" }] as FileDiffMetadata[] });
  drafts.removeDraft(mine.id);
  expect(store.get().drafts).toEqual([]);
  store.set({ current: 1 });
  toasts.at(-1)?.actionProps?.onClick?.();
  expect(store.get().drafts.map((d) => d.id)).toEqual([mine.id]);
  expect(store.get().current).toBe(0);
  expect(store.get().focused).toBe(mine.id);
  drafts.dispose();
});

test("a comment left empty goes, however you left it; one with something in it stays", async () => {
  const { drafts, store } = setUp(async () => ({}));
  drafts.startComment();
  // Another file, a jump, a reading of the file again: each only closes the composer.
  store.set({ editing: null, current: 0 });
  expect(store.get().drafts).toEqual([]);
  drafts.startComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "half a thought" });
  store.set({ editing: null });
  expect(store.get().drafts.map((d) => d.body)).toEqual(["half a thought"]);
  // Its lines being edited in the diff isn't leaving it.
  drafts.startFileComment();
  const other = store.get().editing as string;
  store.set({ editing: null, suggesting: { draftId: other, path: "a.ts", start: 2, end: 2, ending: false } });
  expect(store.get().drafts).toHaveLength(2);
  store.set({ suggesting: null });
  drafts.letGo(other);
  expect(store.get().drafts).toHaveLength(1);
  drafts.dispose();
});

test("a comment on its way to GitHub isn't edited or deleted meanwhile", async () => {
  const { drafts, store } = setUp(async () => ({}));
  drafts.startComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "x" });
  drafts.finishEditing();
  for (const sending of ["review" as const, { comment: id }]) {
    store.set({ post: { ...NOTHING_POSTED, sending } });
    drafts.editDraft(id);
    drafts.removeDraft(id);
    expect(store.get().editing).toBeNull();
    expect(store.get().drafts).toHaveLength(1);
  }
  store.set({ post: NOTHING_POSTED });
  drafts.editDraft(id);
  expect(store.get().editing).toBe(id);
  drafts.dispose();
});

test("going to a comment again brings it up again", () => {
  const { drafts, store } = setUp(async () => ({}));
  drafts.startFileComment();
  const id = store.get().editing as string;
  drafts.updateDraft(id, { body: "x" });
  drafts.focusDraft(id);
  const first = store.get().shown;
  drafts.focusDraft(id);
  expect(store.get().shown).toEqual({ id });
  expect(store.get().shown).not.toBe(first);
  drafts.dispose();
});

test("] and [ go round the comments past a dismissed finding, from nowhere to the first or the last, and are off with none", async () => {
  const { drafts, store } = setUp(async () => ({}));
  const at = (id: string, start: number, proposal?: object) =>
    ({ id, path: "a.ts", side: "additions", start, end: start, body: id, suggestion: null, proposal }) as Draft;
  store.set({ drafts: [at("folded", 9, { severity: "nit", dismissed: true })] });
  expect(hasDraftToGoTo(store.get())).toBe(false);
  store.set({ drafts: [at("one", 1), at("two", 5), at("folded", 9, { severity: "nit", dismissed: true })] });
  expect(hasDraftToGoTo(store.get())).toBe(true);
  drafts.focusAdjacentDraft(-1);
  expect(store.get().focused).toBe("two");
  drafts.focusAdjacentDraft(1);
  expect(store.get().focused).toBe("one");
  store.set({ focused: null });
  drafts.focusAdjacentDraft(1);
  expect(store.get().focused).toBe("one");
  drafts.focusAdjacentDraft(-1);
  expect(store.get().focused).toBe("two");
  drafts.dispose();
});
