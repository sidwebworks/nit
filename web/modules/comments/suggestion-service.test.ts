import { expect, test } from "bun:test";
import type { FileDiffEditCompleteEvent, FileDiffMetadata } from "@pierre/diffs";
import type { Draft } from "~/shared/server/wire";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import type { SuggestionSlice } from "./suggestion-service";
import { SuggestionService } from "./suggestion-service";

const FILE = "one\ntwo\nthree\nfour";
const draft = { id: "d1", path: "a.ts", side: "additions", start: 2, end: 3, suggestion: null } as Draft;

function setUp() {
  const { manager, titles: toasts } = fakeToasts();
  const store = new Store<SuggestionSlice>({
    suggesting: null,
    drafts: [draft],
    files: [{ name: "a.ts", isPartial: false } as FileDiffMetadata],
    current: 0,
    editing: "d1",
    focused: null,
    browse: null,
    searchOpen: false,
  });
  const updates: unknown[] = [];
  const review = {
    openFile() {},
    hydrateFile: async () => {},
    getFileContents: async () => ({ old: null, new: FILE }),
  };
  const suggestions = new SuggestionService(
    store,
    review,
    { updateDraft: (_id, patch) => void updates.push(patch), letGo: (id) => void updates.push(`let go ${id}`) },
    new NotificationService(manager),
  );
  const edited = (contents: string) =>
    ({ newFile: { contents } }) as unknown as FileDiffEditCompleteEvent<unknown, undefined>;
  return { suggestions, store, updates, toasts, edited };
}

test("the edited lines become the draft's suggestion, and the comment reopens", async () => {
  const { suggestions, store, updates, edited } = setUp();
  await suggestions.startSuggestion("d1");
  expect(store.get().suggesting).toMatchObject({ draftId: "d1", start: 2, end: 3 });
  suggestions.finishSuggestion(true);
  await suggestions.completeSuggestion(edited("one\nTWO\nTHREE\nfour"));
  expect(updates).toEqual([{ suggestion: "TWO\nTHREE" }]);
  expect(store.get()).toMatchObject({ suggesting: null, editing: "d1" });
});

test("an edit outside the commented lines is refused, and Esc keeps nothing", async () => {
  const { suggestions, updates, toasts, edited } = setUp();
  await suggestions.startSuggestion("d1");
  suggestions.finishSuggestion(true);
  await suggestions.completeSuggestion(edited("ONE\ntwo\nthree\nfour"));
  await suggestions.startSuggestion("d1");
  suggestions.finishSuggestion(false);
  await suggestions.completeSuggestion(edited("one\nX\nthree\nfour"));
  expect(updates).toEqual([]);
  expect(toasts).toEqual(["Edits outside lines 2–3 can't be a suggestion. Kept the last one."]);
});

test("going to another file keeps what was typed, and opens no composer there", async () => {
  const { suggestions, store, updates, edited } = setUp();
  await suggestions.startSuggestion("d1");
  store.set({ files: [...store.get().files, { name: "b.ts" } as FileDiffMetadata], current: 1 });
  await suggestions.completeSuggestion(edited("one\nTWO\nthree\nfour"));
  expect(updates).toEqual([{ suggestion: "TWO\nthree" }, "let go d1"]);
  expect(store.get()).toMatchObject({ suggesting: null, editing: null });
});
