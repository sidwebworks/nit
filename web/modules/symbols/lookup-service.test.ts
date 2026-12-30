import { expect, test } from "bun:test";
import type { FileDiffMetadata } from "@pierre/diffs";
import { Effect, Schedule } from "effect";
import { noop } from "~/shared/lib/lifecycle";
import { onTestClock, wait } from "~/shared/lib/test-clock";
import type { IntelStatus } from "~/shared/server/nit";
import { Store } from "~/shared/state/service";
import type { LookupApi, LookupSlice } from "./lookup-service";
import { hasLookupLine, LookupService, lookupLineOf, signatureOf, untilReady } from "./lookup-service";

onTestClock();
const place = (path: string, line: number) => ({ path, line, col: 0, preview: "" });

function setUp(api: Partial<LookupApi>) {
  const store = new Store<LookupSlice>({
    peek: null,
    browse: null,
    cursor: { side: "additions", line: 4 },
    files: [{ name: "a.ts" } as FileDiffMetadata],
    current: 0,
  });
  const opened: unknown[] = [];
  const lookups = new LookupService(store, api as LookupApi, { openLocation: (at) => void opened.push(at) });
  return { lookups, store, opened };
}

test("one definition in the repo is a jump, with no loading card flashed", async () => {
  const { lookups, store, opened } = setUp({
    definition: async () => ({ results: [place("b.ts", 9)], source: "lsp", name: "run" }) as never,
  });
  await lookups.lookUp("definition", { name: "run" });
  expect(opened).toEqual([place("b.ts", 9)]);
  expect(store.get().peek).toBeNull();
});

test("a slow answer shows the loading card first; several places show in the peek", async () => {
  let answer: (value: unknown) => void = noop;
  const { lookups, store } = setUp({
    definition: () =>
      new Promise((resolve) => {
        answer = resolve;
      }) as never,
  });
  const looking = lookups.lookUp("definition", { name: "run" });
  await wait(200);
  expect(store.get().peek?.status).toBe("loading");
  answer({ results: [place("b.ts", 9), place("c.ts", 2)], source: "tree-sitter", name: "run" });
  await looking;
  expect(store.get().peek).toMatchObject({
    kind: "definition",
    status: "ready",
    results: [{ path: "b.ts" }, { path: "c.ts" }],
  });
});

test("a definition the server can't see says why in the peek", async () => {
  const why = "The TypeScript server has nothing on `writeFileSync`, from `node:fs`: it can't see that package.";
  const { lookups, store } = setUp({
    definition: async () => ({ results: [], source: "tree-sitter", name: "writeFileSync", note: why }) as never,
  });
  await lookups.lookUp("definition", { name: "writeFileSync" });
  expect(store.get().peek).toMatchObject({ kind: "definition", status: "ready", results: [], note: why });
});

test("several names on the line open the picker, each name once", async () => {
  const { lookups, store } = setUp({
    identifiers: async () => [
      { name: "a", col: 0 },
      { name: "b", col: 4 },
      { name: "a", col: 8 },
    ],
  });
  await lookups.lookUp("references");
  expect(store.get().peek).toMatchObject({
    kind: "pick",
    status: "ready",
    identifiers: [{ name: "a" }, { name: "b" }],
  });
  lookups.closePeek();
  expect(store.get().peek).toBeNull();
  expect(signatureOf("```ts\nfunction run(): void\n```\ndocs")).toBe("function run(): void");
});

test("a definition nothing has read yet is asked again once the file's language server is ready", async () => {
  const answers = [
    { results: [], source: null, name: "greet" },
    { results: [place("lib.nix", 1)], source: "lsp", name: "greet" },
  ];
  const status = { providers: [{ id: "nix", source: "lsp", state: "ready" }], file: { path: "a.ts", provider: "nix" } };
  const { lookups, store } = setUp({
    definition: async () => answers.shift() as never,
    intelStatus: async () => status as never,
  });
  await lookups.lookUp("definition", { name: "greet" });
  await wait(50);
  expect(store.get().peek).toMatchObject({ results: [{ path: "lib.nix" }], source: "lsp" });
});

test("the re-ask waits while the server loads and goes once it is ready", async () => {
  const states = ["starting", "loading", "ready"];
  const status = async () =>
    ({
      providers: [{ id: "go", source: "lsp", state: states.shift() ?? "ready" }],
      file: { path: "main.go", provider: "go" },
    }) as unknown as IntelStatus;
  const ready = (path: string, ask: () => Promise<IntelStatus>, times = 5) =>
    Effect.runPromise(untilReady(path, ask, Schedule.recurs(times)));
  expect(await ready("main.go", status)).toBe(true);
  expect(states).toEqual([]);
  // No server for the file, or one that never settles: no question.
  const none = async () => ({ providers: [], file: { path: "x", provider: "tree-sitter" } }) as unknown as IntelStatus;
  expect(await ready("x", none)).toBe(false);
  states.push("starting", "starting", "starting");
  expect(await ready("main.go", status, 2)).toBe(false);
});

test("the language server isn't asked about again once the card it was for has gone", async () => {
  let asked = 0;
  const { lookups, store } = setUp({
    definition: async () => ({ results: [], source: null, name: "greet" }) as never,
    intelStatus: async () => {
      asked++;
      return {
        providers: [{ id: "nix", source: "lsp", state: "loading" }],
        file: { path: "a.ts", provider: "nix" },
      } as never;
    },
  });
  await lookups.lookUp("definition", { name: "greet" });
  await wait(20);
  expect(asked).toBe(1);
  // Gone another way than Esc: something else took its place.
  store.set({ peek: null });
  await wait(1_600);
  expect(asked).toBe(1);
});

test("the next lookup, or Esc, drops the last one's question on the server too", async () => {
  const dropped: string[] = [];
  const { lookups } = setUp({
    definition: ((_at: unknown, by: { name: string }, signal: AbortSignal) =>
      new Promise(() => signal.addEventListener("abort", () => dropped.push(by.name)))) as never,
  });
  void lookups.lookUp("definition", { name: "run" });
  void lookups.lookUp("definition", { name: "stop" });
  expect(dropped).toEqual(["run"]);
  lookups.closePeek();
  expect(dropped).toEqual(["run", "stop"]);
});

test("disposing drops the active lookup's question and its late answer", async () => {
  const dropped: string[] = [];
  const answer = Promise.withResolvers<unknown>();
  const { lookups, store, opened } = setUp({
    definition: ((_at: unknown, by: { name: string }, signal: AbortSignal) => {
      signal.addEventListener("abort", () => dropped.push(by.name));
      return answer.promise;
    }) as never,
  });
  const looking = lookups.lookUp("definition", { name: "run" });
  lookups.dispose();
  expect(dropped).toEqual(["run"]);
  answer.resolve({ results: [place("b.ts", 9)], source: "lsp", name: "run" });
  await looking;
  expect(store.get().peek).toBeNull();
  expect(opened).toEqual([]);
});

test("a lookup nit can't answer says why, whether or not its card was up", async () => {
  const { lookups, store } = setUp({
    definition: () => Promise.reject(new Error("nit is starting")),
  });
  await lookups.lookUp("definition", { name: "run" });
  expect(store.get().peek).toMatchObject({ status: "error", error: "nit is starting" });
});

test("no loading card shows on a file you went to while the lookup was slow", async () => {
  const { lookups, store } = setUp({ definition: () => new Promise(noop) as never });
  store.set({ files: [{ name: "a.ts" }, { name: "b.ts" }] as FileDiffMetadata[] });
  void lookups.lookUp("definition", { name: "run" });
  store.set({ current: 1 });
  await wait(200);
  expect(store.get().peek).toBeNull();
  lookups.closePeek();
});

test("Esc during a slow lookup keeps the peek closed, and its late answer is dropped", async () => {
  const answer = Promise.withResolvers<unknown>();
  const { lookups, store, opened } = setUp({ definition: () => answer.promise as never });
  const looking = lookups.lookUp("definition", { name: "run" });
  lookups.closePeek();
  await wait(200);
  expect(store.get().peek).toBeNull();
  answer.resolve({ results: [place("b.ts", 9)], source: "lsp", name: "run" });
  await looking;
  expect(store.get().peek).toBeNull();
  expect(opened).toEqual([]);
});

test("on a removed line, a declaration the change removed opens on the old side, or shows in the peek", async () => {
  const removed = { ...place("a.ts", 7), removed: true, side: "deletions" };
  const { lookups, store, opened } = setUp({
    definition: async () => ({ results: [removed], source: "tree-sitter", name: "discount" }) as never,
  });
  store.set({ cursor: { side: "deletions", line: 3 } });
  await lookups.lookUp("definition", { name: "discount" });
  expect(opened).toEqual([removed]);
  // Its file isn't in the review: nowhere to jump, so the peek shows it.
  const elsewhere = { ...removed, path: "gone.ts" };
  const other = setUp({
    definition: async () => ({ results: [elsewhere], source: "tree-sitter", name: "discount" }) as never,
  });
  other.store.set({ cursor: { side: "deletions", line: 3 } });
  await other.lookups.lookUp("definition", { name: "discount" });
  expect(other.opened).toEqual([]);
  expect(other.store.get().peek).toMatchObject({ kind: "definition", results: [{ path: "gone.ts", removed: true }] });
});

test("a late answer moves no one who went to another file meanwhile, and shows no card there", async () => {
  for (const results of [[place("c.ts", 9)], [place("c.ts", 9), place("d.ts", 2)]]) {
    let answer: (value: unknown) => void = noop;
    const { lookups, store, opened } = setUp({
      definition: () =>
        new Promise((resolve) => {
          answer = resolve;
        }) as never,
    });
    store.set({ files: [{ name: "a.ts" }, { name: "b.ts" }] as FileDiffMetadata[] });
    const looking = lookups.lookUp("definition", { name: "run" });
    store.set({ current: 1, peek: null });
    answer({ results, source: "lsp", name: "run" });
    await looking;
    expect(opened).toEqual([]);
    expect(store.get().peek).toBeNull();
  }
});

test("a lookup starts from the cursor in the open file, or the line of a file outside the review; with neither the lookups are off", () => {
  const { store } = setUp({});
  expect(lookupLineOf(store.get())).toEqual({ side: "additions", line: 4 });
  store.set({ browse: { path: "elsewhere/c.ts", line: 7, lines: 0 } });
  expect(lookupLineOf(store.get())).toEqual({ side: "additions", line: 7 });
  // A picture: no lines, so no cursor.
  store.set({ browse: null, cursor: null });
  expect(hasLookupLine(store.get())).toBe(false);
  store.set({ cursor: { side: "additions", line: 4 }, files: [] });
  expect(hasLookupLine(store.get())).toBe(false);
});

test("references say where the name was asked about, for a file only a language server reads", async () => {
  const asked: unknown[] = [];
  const { lookups } = setUp({
    identifiers: async () => [{ name: "mkOption", col: 6 }],
    references: async (...args) => {
      asked.push(args.slice(0, 2));
      return { name: "mkOption", changed: [], untouched: [], text: [], truncated: false, source: "lsp" };
    },
  });
  await lookups.lookUp("references", { col: 8 });
  expect(asked).toEqual([["mkOption", { path: "a.ts", side: "additions", line: 4, col: 6 }]]);
});
