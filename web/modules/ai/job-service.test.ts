import { expect, test } from "bun:test";
import { Effect } from "effect";
import { Locked, NeedsGitHub, Unsure } from "~/shared/server/answers";
import type { Draft, Job } from "~/shared/server/wire";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import type { State } from "~/shared/state/state";
import { JobService } from "./job-service";
import type { ILicenseService } from "./license-service";

const job = (patch: Partial<Job>): Job =>
  ({
    id: "j1",
    kind: "guide",
    state: "running",
    error: null,
    found: 0,
    dropped: [],
    answer: "",
    at: null,
    ...patch,
  }) as Job;

function setUp(api: object = {}) {
  const { manager, titles: toasts, toasts: shown, buttons: actions } = fakeToasts();
  const store = new Store<State>({ job: null, agentActivity: [], drafts: [], asks: [], files: [] } as unknown as State);
  const calls: string[] = [];
  const license = {
    loadLicense: async () => void calls.push("license"),
    openProSettings: () => calls.push("pro"),
  } as unknown as ILicenseService;
  const jobs = new JobService(
    store,
    api as never,
    new NotificationService(manager),
    { loadReview: async () => void calls.push("reload"), getSelection: () => null },
    {
      focusDraft: (id: string) => void calls.push(`focus ${id}`),
      startComment() {},
      updateDraft() {},
      replaceDraft: (next) => store.set((s) => ({ drafts: s.drafts.map((d) => (d.id === next.id ? next : d)) })),
    },
    { goToLine: async () => {}, openLocation: (at) => void calls.push(`open ${at.path}:${at.line}`) },
    license,
    { updatePreferences: (p: object) => void calls.push(`prefs ${JSON.stringify(p)}`) },
  );
  return { jobs, store, calls, toasts, shown, actions };
}

test("a guide that finishes turns the guide on and reads the review again", async () => {
  const { jobs, calls } = setUp();
  jobs.handleEvent({ type: "job", job: job({}) });
  jobs.handleEvent({ type: "job", job: job({ state: "done" }) });
  await Promise.resolve();
  expect(calls).toEqual(['prefs {"guided":true}', "reload"]);
});

test("an answer streams in while its job runs", () => {
  const { jobs, store } = setUp();
  jobs.handleEvent({ type: "job", job: job({ kind: "ask" }) });
  jobs.handleEvent({ type: "delta", text: "Hel" });
  jobs.handleEvent({ type: "delta", text: "lo" });
  expect(store.get().job?.answer).toBe("Hello");
});

test("Community is told so, with a way to nit Pro, instead of an error", async () => {
  const { jobs, calls, toasts } = setUp({
    guide: () => Effect.fail(new Locked("AI features are in nit Pro.", "community")),
  });
  await jobs.guide();
  expect(calls).toEqual(["license"]);
  expect(toasts).toEqual(["AI features are in nit Pro."]);
});

test("a co-review nit didn't answer about isn't said to be refused: it may have started", async () => {
  const { jobs, store, toasts, calls } = setUp({
    coreview: () => Effect.fail(new Unsure({ asked: "POST /api/coreview", cause: null })),
  });
  await jobs.coreview();
  expect(toasts).toEqual(["Couldn't start the co-review."]);
  expect(calls).toEqual([]);
  expect(store.get().job).toBeNull();
});

test("a job the live stream ended before its request answered stays ended", async () => {
  const { promise, resolve: answer } = Promise.withResolvers<{ job: Job }>();
  const { jobs, store } = setUp({ guide: () => Effect.promise(() => promise) });
  const started = jobs.guide();
  jobs.handleEvent({ type: "job", job: job({}) });
  jobs.handleEvent({ type: "job", job: job({ state: "failed", error: "boom" }) });
  answer({ job: job({}) });
  await started;
  expect(store.get().job?.state).toBe("failed");
});

test("a co-review that finds nothing says what it read, and its toast opens the card", async () => {
  const { jobs, store, toasts, shown, actions } = setUp();
  const report = { covered: [{ path: "a.ts", note: "x" }], files: 3 } as Job["report"];
  jobs.handleEvent({ type: "job", job: job({ kind: "review" }) });
  jobs.handleEvent({ type: "job", job: job({ kind: "review", state: "done", report }) });
  await Promise.resolve();
  await Promise.resolve();
  expect(toasts).toEqual(["AI found nothing to raise"]);
  expect(shown[0]?.description).toBe("Read 1 of 3 files");
  actions()[0]?.();
  expect(store.get().beside).toBe("ai");
});

test("rules from past reviews read the review again, and their toast shows REVIEW.md, in the diff or not", async () => {
  const { jobs, calls, toasts, actions } = setUp();
  jobs.handleEvent({ type: "job", job: job({ kind: "learn" }) });
  jobs.handleEvent({ type: "job", job: job({ kind: "learn", state: "done", found: 3 }) });
  await Promise.resolve();
  await Promise.resolve();
  expect(calls).toEqual(["reload"]);
  expect(toasts).toEqual(["Added 3 rules to REVIEW.md"]);
  actions()[0]?.();
  expect(calls).toEqual(["reload", "open REVIEW.md:1"]);
});

test("reading past reviews without a GitHub sign-in offers one", async () => {
  const { jobs, store, toasts, actions } = setUp({
    learn: () => Effect.fail(new NeedsGitHub()),
  });
  await jobs.learn();
  expect(toasts).toEqual(["Reading the last 50 merged pull requests…", "Sign in to GitHub to read past reviews."]);
  actions()[0]?.();
  expect(store.get()).toMatchObject({
    settingsOpen: true,
    settingsPage: "plugins",
    settingsDrawer: "github",
  });
});

test("the co-review is its next finding in the code, and the AI panel once none waits", () => {
  const { jobs, store, calls } = setUp();
  const finding = (id: string, start: number) => ({ id, path: "a.ts", start, end: start, proposal: {} });
  store.set({ files: [{ name: "a.ts" }], drafts: [finding("f2", 9), finding("f1", 2)] } as never);
  jobs.openCoReview();
  store.set({ focused: "f1" });
  jobs.openCoReview();
  store.set({ focused: "f2" });
  jobs.openCoReview();
  expect(calls).toEqual(["focus f1", "focus f2", "focus f1"]);
  expect(store.get().beside).not.toBe("ai");
  store.set({ drafts: [] });
  jobs.openCoReview();
  expect(store.get().beside).toBe("ai");
});

test("a finding accepted is taken back by undo, unless you have changed it since", () => {
  const { jobs, store, toasts, actions } = setUp();
  const finding = (id: string) =>
    ({ id, path: "a.ts", start: 1, end: 1, body: id, suggestion: null, proposal: { severity: "nit" } }) as Draft;
  const yours = () =>
    store
      .get()
      .drafts.filter((d) => !d.proposal)
      .map((d) => d.id);
  store.set({ drafts: [finding("a"), finding("b")] });
  jobs.accept("a");
  expect(yours()).toEqual(["a"]);
  expect(toasts).toEqual(["Finding accepted"]);
  actions().at(-1)?.();
  expect(yours()).toEqual([]);

  jobs.acceptAll();
  expect(toasts.slice(1)).toEqual(["All findings answered", "2 findings accepted"]);
  store.set((s) => ({ drafts: s.drafts.map((d) => (d.id === "b" ? { ...d, body: "my words" } : d)) }));
  actions().at(-1)?.();
  expect(yours()).toEqual(["b"]);
});

test("accepting some of the findings accepts only those, and doesn't say they're all answered", () => {
  const { jobs, store, toasts } = setUp({});
  const finding = (id: string) =>
    ({ id, path: "a.ts", start: 1, end: 1, body: id, suggestion: null, proposal: { severity: "nit" } }) as Draft;
  store.set({ drafts: [finding("a"), finding("b"), finding("c")] });
  jobs.acceptAll(["a", "c"]);
  expect(
    store
      .get()
      .drafts.filter((d) => !d.proposal)
      .map((d) => d.id),
  ).toEqual(["a", "c"]);
  expect(toasts).toEqual(["2 findings accepted"]);
});

test("a co-review started from the pull request panel shows its progress in the AI panel", async () => {
  const { jobs, store } = setUp({ coreview: () => Effect.succeed({ job: job({ kind: "review" }) }) });
  store.set({ page: "overview", beside: "comments" } as Partial<State>);
  await jobs.coreview("risks");
  const s = store.get();
  expect([s.beside, s.page, s.job?.state]).toEqual(["ai", "files", "running"]);
});

test("in focus mode, a co-review started or opened shows the AI panel, which focus mode would hide", async () => {
  const { jobs, store } = setUp({ coreview: () => Effect.succeed({ job: job({ kind: "review" }) }) });
  store.set({ focusMode: true });
  await jobs.coreview();
  expect([store.get().focusMode, store.get().beside]).toEqual([false, "ai"]);
  store.set({ focusMode: true, beside: null });
  jobs.openCoReview();
  expect([store.get().focusMode, store.get().beside]).toEqual([false, "ai"]);
});

test("asking for a reading order shows the file list, where it arrives and its making is said", async () => {
  const { jobs, store } = setUp({ guide: () => Effect.succeed({ job: job({}) }) });
  store.set({ sidebar: false, narrow: false } as Partial<State>);
  await jobs.guide();
  expect(store.get().sidebar).toBe(true);

  store.set({ job: null, narrow: true, overlay: null } as Partial<State>);
  await jobs.guide();
  expect(store.get().overlay).toBe("files");
});

test("a reading order that finishes while the file list is closed says so, and Show opens the list", async () => {
  const { jobs, store, toasts, actions } = setUp();
  store.set({ sidebar: false, narrow: false } as Partial<State>);
  jobs.handleEvent({ type: "job", job: job({}) });
  jobs.handleEvent({ type: "job", job: job({ state: "done" }) });
  await Promise.resolve();
  await Promise.resolve();
  expect(toasts).toEqual(["Reading order ready"]);
  actions()[0]?.();
  expect(store.get().sidebar).toBe(true);
});

test("a reading order that finishes in the open file list says nothing more", async () => {
  const { jobs, store, toasts } = setUp();
  store.set({ sidebar: true, narrow: false } as Partial<State>);
  jobs.handleEvent({ type: "job", job: job({}) });
  jobs.handleEvent({ type: "job", job: job({ state: "done" }) });
  await Promise.resolve();
  await Promise.resolve();
  expect(toasts).toEqual([]);
});

test("Review on proposed comments answered meanwhile says they are all answered", async () => {
  const { jobs, store, toasts, actions } = setUp();
  jobs.handleEvent({ type: "job", job: job({ kind: "review" }) });
  jobs.handleEvent({ type: "job", job: job({ kind: "review", state: "done", found: 1 }) });
  await Promise.resolve();
  await Promise.resolve();
  expect(toasts).toEqual(["AI proposed 1 comment"]);
  store.set({ drafts: [{ id: "a", proposal: null }] } as never);
  actions()[0]?.();
  expect(toasts).toEqual(["AI proposed 1 comment", "All findings answered"]);
  actions()[1]?.();
  expect(store.get()).toMatchObject({ beside: "comments" });
});

test("a toast's panel opens over the review when the conflict view, which has no panels, is up", async () => {
  const { jobs, store, actions } = setUp();
  store.set({ view: "conflicts" } as Partial<State>);
  jobs.handleEvent({ type: "job", job: job({ kind: "review" }) });
  jobs.handleEvent({ type: "job", job: job({ kind: "review", state: "done" }) });
  await Promise.resolve();
  await Promise.resolve();
  actions()[0]?.();
  expect(store.get()).toMatchObject({ view: "review", beside: "ai" });

  store.set({ view: "conflicts", beside: null } as Partial<State>);
  jobs.openCoReview();
  expect(store.get()).toMatchObject({ view: "review", beside: "ai" });

  const finding = { id: "f", path: "a.ts", start: 1, end: 1, body: "x", suggestion: null, proposal: {} } as Draft;
  store.set({ view: "conflicts", drafts: [finding] } as Partial<State>);
  jobs.accept("f");
  actions().at(-2)?.(); // "Review 1", under the accepted finding's Undo
  expect(store.get()).toMatchObject({ view: "review", beside: "comments" });
});
