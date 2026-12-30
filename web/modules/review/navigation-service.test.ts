import { expect, test } from "bun:test";
import type { FileDiffMetadata } from "@pierre/diffs";
import { onTestClock, wait } from "~/shared/lib/test-clock";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import type { NavigationApi, NavigationEnvironment, NavigationSlice } from "./navigation-service";
import { NavigationService } from "./navigation-service";

onTestClock();

const file = (name: string) =>
  ({
    name,
    isPartial: false,
    hunks: [],
    additionLines: [],
    deletionLines: [],
  }) as unknown as FileDiffMetadata;

function fakeBrowser(search = "") {
  const entries: { state: unknown; url: string }[] = [];
  const location = { pathname: "/r/abc/", search, href: `http://nit/r/abc/${search}` };
  const history = {
    state: null as unknown,
    replaceState(state: unknown, _: string, url: string) {
      this.state = state;
      const at = url.indexOf("?");
      location.search = at === -1 ? "" : url.slice(at);
      entries.push({ state, url: `replace ${url}` });
    },
    pushState(state: unknown, _: string, url: string) {
      this.state = state;
      entries.push({ state, url: `push ${url}` });
    },
    back() {
      entries.push({ state: null, url: "back" });
    },
    go(by: number) {
      entries.push({ state: null, url: `go ${by}` });
    },
  };
  const environment = { location, history, target: new EventTarget() } as unknown as NavigationEnvironment;
  return { environment, entries };
}

function setUp(search = "") {
  const store = new Store<NavigationSlice>({
    browse: null,
    peek: null,
    cursor: null,
    quietCursor: null,
    anchor: null,
    focused: null,
    files: [file("a.ts"), file("b.ts")],
    current: 0,
    fullFiles: new Set(),
    searchOpen: false,
    search: { query: "", regex: false, caseSensitive: false },
    palette: null,
    overlay: null,
    settingsOpen: false,
    settingsPage: "appearance",
    settingsDrawer: null,
    beside: null,
    page: "files",
    narrow: false,
    sidebar: true,
    focusMode: false,
  });
  const opened: number[] = [];
  /** What was asked of the review, in order. */
  const steps: string[] = [];
  const review = {
    openFile: (index: number) => {
      opened.push(index);
      steps.push(`open ${store.get().files[index]?.name}`);
      store.set({ current: index, page: "files" });
    },
    showWholeFile: async (path: string) => {
      steps.push(`whole ${path}`);
      store.set({ fullFiles: new Set([path]) });
    },
  };
  const browser = fakeBrowser(search);
  const { manager } = fakeToasts();
  const navigation = new NavigationService(
    store,
    review,
    {} as NavigationApi,
    new NotificationService(manager),
    browser.environment,
  );
  /** Back or Forward landed on `search`. */
  const land = async (search: string) => {
    browser.environment.location.search = search;
    browser.environment.target.dispatchEvent(new Event("popstate"));
    await wait(0);
  };
  return { navigation, store, opened, steps, land, ...browser };
}

test("cursor moves reach the URL together, a moment after the first", async () => {
  const { navigation, store, entries } = setUp();
  await navigation.applyUrl();
  store.set({ cursor: { side: "additions", line: 3 } });
  store.set({ cursor: { side: "additions", line: 4 } });
  store.set({ cursor: { side: "deletions", line: 5 } });
  expect(entries).toEqual([]);
  await wait(150);
  expect(entries.map((e) => e.url)).toEqual(["replace /r/abc/?file=a.ts&line=5&side=old"]);
  navigation.dispose();
});

test("an address waits for the review: what changes while it loads doesn't write over the place it names", async () => {
  const { store, navigation, entries } = setUp("?open=long.ts");
  store.set({ cursor: { side: "additions", line: 1 } });
  await wait(200);
  expect(entries).toEqual([]);
  await navigation.applyUrl();
  expect(store.get().browse?.path).toBe("long.ts");
  navigation.dispose();
});

test("the URL opens its file at its line, and a jump leaves an entry to come back to", async () => {
  const { navigation, store, opened, entries } = setUp("?file=b.ts&line=7");
  await navigation.applyUrl();
  expect(opened).toEqual([1]); // the file and its line in one step
  expect(store.get().cursor).toEqual({ side: "additions", line: 7 });
  await wait(150);
  entries.length = 0;
  navigation.openLocation({ path: "elsewhere/c.ts", line: 2 });
  expect(entries.map((e) => e.url)).toEqual(["push http://nit/r/abc/?file=b.ts&line=7"]);
  expect(store.get().browse).toEqual({ path: "elsewhere/c.ts", line: 2, lines: 0 });
  navigation.goBack();
  expect(entries.at(-1)?.url).toBe("back");
  navigation.dispose();
});

test("a declaration the change removed opens on the old side of its file, by its base name", async () => {
  const { navigation, store, opened } = setUp();
  store.set({ files: [file("a.ts"), { ...file("b.ts"), prevName: "old/b.ts" }] });
  navigation.openLocation({ path: "old/b.ts", line: 3, side: "deletions" });
  await wait(0);
  expect(opened.at(-1)).toBe(1);
  expect(store.get().cursor).toEqual({ side: "deletions", line: 3 });
  // A base file the review doesn't show isn't browsed: the working tree has no such file.
  navigation.openLocation({ path: "gone.ts", line: 1, side: "deletions" });
  expect(store.get().browse).toBeNull();
  navigation.dispose();
});

test("opening a panel adds an entry, another Settings page another, and closing goes back to where it opened", async () => {
  const { navigation, store, entries } = setUp("?file=a.ts");
  await navigation.applyUrl();
  entries.length = 0;
  store.set({ settingsOpen: true });
  expect(entries.map((e) => e.url)).toEqual([
    "replace /r/abc/?file=a.ts",
    "push /r/abc/?file=a.ts&panel=settings&page=appearance",
  ]);
  store.set({ settingsPage: "mcp" });
  expect(entries.at(-1)).toEqual({
    state: { depth: 2, under: 0, from: "/r/abc/?file=a.ts" },
    url: "push /r/abc/?file=a.ts&panel=settings&page=mcp",
  });
  store.set({ settingsOpen: false });
  expect(entries.at(-1)?.url).toBe("go -2");
  navigation.dispose();
});

test("an address with a panel opens it, and Back to one without closes it", async () => {
  const { navigation, store, land, entries } = setUp("?file=a.ts&panel=settings&page=ai");
  await navigation.applyUrl();
  expect(store.get().settingsOpen).toBe(true);
  expect(store.get().settingsPage).toBe("ai");
  entries.length = 0;
  await land("?file=a.ts&panel=pr");
  expect(store.get().settingsOpen).toBe(false);
  expect(store.get().page).toBe("overview");
  await land("?file=a.ts");
  expect(store.get().page).toBe("files");
  // History moved the page: nothing is pushed or gone back to in answer.
  expect(entries.filter((e) => !e.url.startsWith("replace"))).toEqual([]);
  navigation.dispose();
});

test("an address with a page over a file opens on the page, the file ready under it", async () => {
  const { navigation, store } = setUp("?file=b.ts&panel=pr");
  await navigation.applyUrl();
  expect(store.get()).toMatchObject({ page: "overview", current: 1 });
  navigation.dispose();
});

test("a page picked while the review loads stays, over the one the address names", async () => {
  const picked = setUp("?file=b.ts");
  picked.store.set({ page: "commits" });
  await picked.navigation.applyUrl();
  expect(picked.store.get()).toMatchObject({ page: "commits", current: 1 });
  picked.navigation.dispose();

  // From the page the address opened on, back to the code.
  const left = setUp("?file=b.ts&panel=pr");
  left.store.set({ page: "overview" });
  left.store.set({ page: "files" });
  await left.navigation.applyUrl();
  expect(left.store.get()).toMatchObject({ page: "files", current: 1 });
  left.navigation.dispose();
});

test("a panel closed after you moved underneath leaves you where you are", async () => {
  const { navigation, store, entries } = setUp("?file=a.ts");
  await navigation.applyUrl();
  store.set({ page: "overview" });
  store.set({ current: 1 });
  entries.length = 0;
  store.set({ page: "files" });
  expect(entries.map((e) => e.url)).toEqual(["replace /r/abc/?file=b.ts"]);
  // Loaded straight onto a panel, there is no entry to go back to either.
  const direct = setUp("?file=a.ts&panel=pr");
  await direct.navigation.applyUrl();
  direct.entries.length = 0;
  direct.store.set({ page: "files" });
  expect(direct.entries.map((e) => e.url)).toEqual(["replace /r/abc/?file=a.ts"]);
  navigation.dispose();
  direct.navigation.dispose();
});

test("a jump made as a panel closes stays, and Back returns to where the panel opened", async () => {
  const { navigation, store, opened, environment, land, entries } = setUp("?file=a.ts");
  await navigation.applyUrl();
  store.set({ page: "overview" });
  entries.length = 0;
  // A comment picked on the overview: the page closes, then its file and line.
  store.set({ page: "files" });
  store.set({ current: 1, cursor: { side: "additions", line: 9 }, focused: "d" });
  expect(entries.map((e) => e.url)).toEqual(["go -1"]);
  opened.length = 0;
  // The browser gets to the entry the panel opened from, a moment later.
  Object.assign(environment.history, { state: { depth: 0 } });
  await land("?file=a.ts");
  expect(opened).toEqual([]);
  expect(store.get().current).toBe(1);
  expect(store.get().focused).toBe("d");
  expect(entries.slice(1).map((e) => e.url)).toEqual(["push /r/abc/?file=b.ts&line=9"]);
  // Back from there is yours, and is followed.
  await land("?file=a.ts");
  expect(store.get().current).toBe(0);
  navigation.dispose();
});

test("a panel closed with nothing picked adds no entry, and leaves the comment you were on", async () => {
  const { navigation, store, opened, environment, land, entries } = setUp("?file=a.ts");
  await navigation.applyUrl();
  store.set({ focused: "d" });
  store.set({ page: "overview" });
  store.set({ page: "files" });
  entries.length = 0;
  opened.length = 0;
  Object.assign(environment.history, { state: { depth: 0 } });
  await land("?file=a.ts");
  expect(entries).toEqual([]);
  expect(opened).toEqual([]);
  expect(store.get().focused).toBe("d");
  navigation.dispose();
});

test("a jump from under a panel closes it, and its entry is made once the panel's is gone", async () => {
  const { navigation, store, environment, land, entries } = setUp("?file=a.ts");
  await navigation.applyUrl();
  store.set({ page: "overview" });
  entries.length = 0;
  store.set({ page: "files" });
  navigation.openLocation({ path: "elsewhere/c.ts", line: 2 });
  // Nothing is pushed on the entry about to be left.
  expect(entries.map((e) => e.url)).toEqual(["go -1"]);
  await wait(150);
  expect(entries.length).toBe(1);
  Object.assign(environment.history, { state: { depth: 0 } });
  await land("?file=a.ts");
  expect(store.get().browse?.path).toBe("elsewhere/c.ts");
  expect(store.get().page).toBe("files");
  expect(entries.at(-1)?.url).toBe("push /r/abc/?open=elsewhere/c.ts&line=2");
  navigation.dispose();
});

test("a file, a line and a symbol go to the code, and the pane beside it stays unless it is over it", async () => {
  for (const narrow of [false, true])
    for (const jump of ["file", "line", "symbol"]) {
      const { navigation, store, opened } = setUp("?file=a.ts");
      await navigation.applyUrl();
      store.set({ page: "overview", beside: "comments", narrow });
      opened.length = 0;
      if (jump === "file") navigation.goToFile(1);
      else if (jump === "line") await navigation.goToLine(1, "deletions", 3);
      else
        await navigation.revealSymbol(
          { name: "f", kind: "function", line: 1, nameLine: 1, endLine: 2 } as never,
          "deletions",
        );
      expect(store.get().page).toBe("files");
      expect(store.get().beside).toBe(narrow ? null : "comments");
      expect(opened.length).toBeGreaterThan(0);
      navigation.dispose();
    }
});

test("search opens in the left pane, over nothing, and brings the pane back when it was away", async () => {
  const { navigation, store } = setUp("?file=a.ts");
  await navigation.applyUrl();
  store.set({ sidebar: false, beside: "comments" });
  navigation.openSearch();
  expect(store.get()).toMatchObject({ searchOpen: true, sidebar: true, beside: "comments" });
  navigation.dispose();
});

test("a way back the browser dropped doesn't swallow your own Back", async () => {
  const { navigation, store, environment, land } = setUp("?file=a.ts");
  await navigation.applyUrl();
  store.set({ page: "overview" });
  store.set({ page: "files" });
  await wait(1050);
  store.set({ current: 1 });
  Object.assign(environment.history, { state: { depth: 0 } });
  await land("?file=a.ts");
  expect(store.get().current).toBe(0);
  navigation.dispose();
});

test("Go back is there after a jump or in a file outside the review, and not before", async () => {
  const { navigation, store, environment } = setUp();
  expect(navigation.canGoBack).toBe(false);
  store.set({ browse: { path: "elsewhere/c.ts", line: 2, lines: 0 } });
  expect(navigation.canGoBack).toBe(true);
  store.set({ browse: null });
  navigation.goToFile(1);
  expect(environment.history.state).toEqual({ depth: 1 });
  expect(navigation.canGoBack).toBe(true);
  navigation.dispose();
});

test("a folded line's file is unfolded before it opens, and a later jump takes the place of one still on its way", async () => {
  const { navigation, store, opened, steps } = setUp();
  const folded = {
    ...file("b.ts"),
    hunks: [{ deletionStart: 1, additionStart: 1, hunkContent: [] }],
  } as unknown as FileDiffMetadata;
  store.set({ files: [file("a.ts"), folded] });
  navigation.openLocation({ path: "b.ts", line: 90 });
  await wait(0);
  expect(steps).toEqual(["whole b.ts", "open b.ts"]);
  store.set({ fullFiles: new Set() });
  opened.length = 0;
  navigation.openLocation({ path: "b.ts", line: 90 });
  navigation.goToFile(0);
  await wait(0);
  expect(opened).toEqual([0]);
  navigation.dispose();
});
