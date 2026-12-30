import { expect, test } from "bun:test";
import { QueryClient } from "@tanstack/react-query";
import { onTestClock, wait } from "../lib/test-clock";
import { DEFAULT_PREFS, type Prefs } from "../server/wire";
import { Store } from "../state/service";
import { fakeToasts } from "./fake-toasts";
import { NotificationService } from "./notification-service";
import { PreferencesService, type PreferencesSlice } from "./preferences-service";

onTestClock();
/** The server answering a save `ms` later, on the test's clock. */
const answerIn = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function setUp(answer: (patch: Partial<Prefs>) => Promise<unknown>) {
  const { manager, toasts } = fakeToasts();
  const store = new Store<PreferencesSlice>({ prefs: { ...DEFAULT_PREFS, wrap: false } });
  const sent: Partial<Prefs>[] = [];
  const preferences = new PreferencesService(
    store,
    (patch) => {
      sent.push(patch);
      return answer(patch);
    },
    new NotificationService(manager),
    new QueryClient(),
  );
  return { preferences, store, sent, toasts };
}

test("a burst of changes sends one save, after the pause", async () => {
  const { preferences, store, sent } = setUp(async () => ({}));
  for (const fontSize of [13, 13.5, 14]) preferences.updatePreferences({ fontSize });
  expect(store.get().prefs.fontSize).toBe(14);
  expect(sent).toEqual([]);
  await wait(350);
  expect(sent).toEqual([{ fontSize: 14 }]);
  preferences.dispose();
});

test("a pick from a list is saved at once, so a reload right after keeps it", () => {
  const { preferences, sent } = setUp(async () => ({}));
  preferences.updatePreferences({ colorVision: "red-green" });
  expect(sent).toEqual([{ colorVision: "red-green" }]);
  preferences.dispose();
});

test("a switch is saved at once, and flips while that is on its way go as one save after it", async () => {
  const { preferences, sent } = setUp(async () => ({}));
  preferences.updatePreferences({ wrap: true });
  expect(sent).toEqual([{ wrap: true }]);
  preferences.updatePreferences({ wrap: false });
  preferences.updatePreferences({ wrap: true });
  preferences.updatePreferences({ wrap: false });
  expect(sent).toEqual([{ wrap: true }]);
  await wait(350);
  expect(sent).toEqual([{ wrap: true }, { wrap: false }]);
  preferences.dispose();
});

test("a refused save puts back the value nit last took and says why, and Try again sends it again", async () => {
  const { preferences, store, sent, toasts } = setUp(async () => {
    throw new Error("not a number");
  });
  preferences.updatePreferences({ wrap: true });
  await wait(350);
  expect(store.get().prefs.wrap).toBe(false);
  expect(toasts.map((t) => [t.title, t.description])).toEqual([["Couldn't save that setting", "not a number"]]);
  toasts[0]?.actionProps?.onClick?.();
  await wait(350);
  expect(sent).toEqual([{ wrap: true }, { wrap: true }]);
  preferences.dispose();
});

test("an edit made just before the last save is answered is saved too", async () => {
  const { preferences, sent } = setUp(() => answerIn(300));
  preferences.updatePreferences({ wrap: true }); // sent at 300, answered at 600
  await wait(500);
  preferences.updatePreferences({ wrap: false }); // its pause ends at 800, after that answer
  await wait(800);
  expect(sent).toEqual([{ wrap: true }, { wrap: false }]);
  preferences.dispose();
});

test("preferences from elsewhere wait for a save still on its way, and a change to what is hidden says so", async () => {
  const { preferences, store } = setUp(() => answerIn(100));
  let reloads = 0;
  preferences.onDidChangeHiddenChanges(() => reloads++);
  preferences.updatePreferences({ wrap: true });
  preferences.applySharedPreferences({ ...DEFAULT_PREFS, wrap: false, pollSeconds: 60 });
  expect(store.get().prefs.wrap).toBe(true);
  expect(store.get().prefs.pollSeconds).toBe(60); // no save of it pending here: the other tab's stands
  await wait(500);
  preferences.applySharedPreferences({ ...DEFAULT_PREFS, wrap: true, hideWhitespace: true });
  expect(store.get().prefs.hideWhitespace).toBe(true);
  expect(reloads).toBe(1);
  preferences.dispose();
});
