import { expect, test } from "bun:test";
import { QueryClient } from "@tanstack/react-query";
import { Effect } from "effect";
import { SimulatedClock } from "xstate";
import { Refused, Unsure } from "~/shared/server/answers";
import type { AboutNit } from "~/shared/server/nit";
import { aboutQuery } from "~/shared/server/query";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import {
  knownOffer,
  mayReload,
  stepLabel,
  type UpdateEnvironment,
  UpdateService,
  type Updating,
  type WhatsNew,
} from "./update-service";

/** A tab's session storage, held in memory. */
function sessionKeeping(): Storage {
  const kept = new Map<string, string>();
  return {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => void kept.set(key, value),
  } as Storage;
}

function setUp(overrides: Partial<UpdateEnvironment> = {}, { settingsOpen = false, known = true } = {}) {
  const { manager, toasts } = fakeToasts();
  const state = {
    updating: null as Updating | null,
    updateFailed: null as string | null,
    updateOpen: false,
    whatsNew: null as WhatsNew | null,
    settingsOpen,
  };
  let seen = 0;
  let told: string | null = null;
  let reloads = 0;
  let nowMs = 100_000;
  const session = sessionKeeping();
  const clock = new SimulatedClock();
  const environment: UpdateEnvironment = {
    mayReload: () => mayReload(nowMs, () => session),
    clock,
    reload: () => void reloads++,
    postUpdate: () => Effect.fail(new Refused("No network", "POST /api/update", 502)),
    readTold: () => told,
    writeTold: (v) => {
      told = v;
    },
    getStatus: async () => {
      throw new Error("nit is away");
    },
    postNotesSeen: async () => {
      seen++;
    },
    ...overrides,
  };
  const queries = new QueryClient();
  if (known) queries.setQueryData(aboutQuery.queryKey, status(null, null));
  const service = new UpdateService(
    new NotificationService(manager),
    { get: () => state, set: (patch) => void Object.assign(state, patch) },
    queries,
    environment,
  );
  return {
    service,
    queries,
    offer: () => knownOffer(queries),
    state,
    toasts,
    seen: () => seen,
    reloads: () => reloads,
    later: (ms: number) => {
      nowMs += ms;
      clock.increment(ms);
    },
  };
}

const found = {
  type: "update" as const,
  current: "1.2.0",
  latest: "1.3.0",
  install: "binary" as const,
  auto: false,
};

test("a found update is kept for the badge, and nothing pops up over the page", () => {
  const { service, state, toasts, offer } = setUp();
  service.handleUpdateFound(found);
  expect(offer()).toEqual({ current: "1.2.0", latest: "1.3.0", install: "binary", auto: false });
  expect(state.updateOpen).toBe(false);
  expect(toasts).toEqual([]);
});

test("an update that didn't start says why until the next try", async () => {
  const { service, state } = setUp();
  service.handleUpdateFound(found);
  await service.startUpdate();
  expect(state).toMatchObject({ updating: null, updateFailed: "No network", updateOpen: true });
  service.handleProgress({ type: "update-progress", stage: "start", done: 0, total: 0, since: 1 });
  expect(state.updateFailed).toBeNull();
});

test("an update nit didn't answer may have started: it isn't said to have failed", async () => {
  const { service, state } = setUp({ postUpdate: () => Effect.fail(new Unsure({ asked: "", cause: null })) });
  service.handleUpdateFound(found);
  await service.startUpdate();
  expect(state).toMatchObject({
    updating: null,
    updateFailed: "nit didn't answer, so the update may not have started.",
  });
});

test("one press is enough: a status read before the server took the update doesn't undo it", async () => {
  const answer = Promise.withResolvers<void>();
  const { service, state, later } = setUp({
    postUpdate: () => Effect.promise(() => answer.promise),
  });
  service.handleUpdateFound(found);
  const started = service.startUpdate();
  // The server is still asking GitHub: it says nothing runs, or the failure before this try.
  service.applyStatus(status(null));
  service.applyStatus(status({ state: "failed", reason: "No network", at: 0 }));
  expect(state).toMatchObject({ updating: { stage: "start" }, updateFailed: null });
  answer.resolve();
  await started;
  // Asked for before the server's answer, and here after it.
  service.applyStatus(status(null));
  expect(state.updating?.stage).toBe("start");
  // From then on the server is believed.
  later(2_000);
  service.applyStatus(status({ state: "failed", reason: "Checksum", at: 0 }));
  expect(state).toMatchObject({ updating: null, updateFailed: "Checksum" });
});

test("an update started in Settings is said there, not in the badge under it", async () => {
  const { service, state } = setUp({ postUpdate: () => Effect.void }, { settingsOpen: true });
  service.handleUpdateFound(found);
  await service.startUpdate();
  expect(state).toMatchObject({ updateOpen: false, updating: { stage: "start" } });
});

test("nit built from source isn't updated: the badge opens on how to", async () => {
  let posts = 0;
  const { service, state } = setUp({
    postUpdate: () => Effect.sync(() => posts++),
  });
  service.handleUpdateFound({ ...found, install: "source" });
  await service.startUpdate();
  expect(posts).toBe(0);
  expect(state).toMatchObject({ updateOpen: true, updating: null });
});

test("the page reloads once for a new build, not for the first hello or the same build, nor twice in a row", () => {
  const { service, reloads, later } = setUp();
  service.handleHello("a");
  service.handleHello("a");
  expect(reloads()).toBe(0);
  service.handleHello("b");
  expect(reloads()).toBe(1);
  later(5_000);
  service.handleHello("c");
  expect(reloads()).toBe(1);
  later(10_000);
  service.handleHello("c");
  expect(reloads()).toBe(2);
});

test("a tab reloads itself once in ten seconds, whatever it reloads for", () => {
  const session = sessionKeeping();
  expect(mayReload(100_000, () => session)).toBe(true);
  expect(mayReload(109_999, () => session)).toBe(false);
  expect(mayReload(110_000, () => session)).toBe(true);
});

test("where storage is blocked, a tab never reloads itself, for it couldn't tell a second reload from the first", () => {
  const blocked = () => {
    throw new DOMException("The operation is insecure.", "SecurityError");
  };
  expect(mayReload(100_000, blocked)).toBe(false);
  expect(mayReload(200_000, blocked)).toBe(false);
});

const status = (update: AboutNit["update"], latest: string | null = "1.3.0"): AboutNit => ({
  version: "1.2.0",
  build: "1.2.0+1",
  latest,
  install: "brew",
  auto: false,
  checks: true,
  service: false,
  canStartAtLogin: true,
  offerLogin: false,
  notesFrom: null,
  update,
});

test("a page that loads while nit updates shows the step, and stops when the server says it's over", () => {
  const { service, state } = setUp();
  service.applyStatus(status({ state: "running", stage: "brew", done: 0, total: 0, since: 5 }));
  expect(state.updating).toEqual({ stage: "brew", done: 0, total: 0, since: 5 });
  service.applyStatus(status(null, null));
  expect(state.updating).toBeNull();
});

test("a page with no live connection hears why an update failed, when it was showing it", () => {
  const { service, state } = setUp();
  service.applyStatus(status({ state: "running", stage: "brew", done: 0, total: 0, since: 5 }));
  service.applyStatus(status({ state: "failed", reason: "Homebrew couldn't upgrade nit", at: 0 }));
  expect(state).toMatchObject({ updating: null, updateFailed: "Homebrew couldn't upgrade nit" });
  // A page that loads after it failed wasn't showing it: only the offer.
  const later = setUp();
  later.service.applyStatus(status({ state: "failed", reason: "Homebrew couldn't upgrade nit", at: 0 }));
  expect(later.state.updateFailed).toBeNull();
});

test("an updated nit says so once, however it was updated, and shows what changed since the one you had", () => {
  const { service, toasts, state, seen } = setUp();
  // Already shown, on this page or another: nothing to say.
  service.applyStatus(status({ state: "updated", to: "1.2.0", at: 0 }, null));
  expect(toasts).toEqual([]);
  const updated = { ...status(null, null), notesFrom: "1.1.0" };
  service.applyStatus(updated);
  service.applyStatus(updated);
  expect(toasts.map((t) => t.title)).toEqual(["Updated to nit 1.2.0"]);
  expect(seen()).toBe(1);
  toasts[0]?.data?.notes?.();
  expect(state.whatsNew).toEqual({ from: "1.1.0", to: "1.2.0", upcoming: false });
});

test("a Homebrew update says which of its steps it is on", () => {
  const at = (stage: Updating["stage"]) => stepLabel({ stage, done: 0, total: 0 }, "1.2.0");
  expect([at("brew"), at("brew-download"), at("install"), at("restart")]).toEqual([
    "Upgrading with Homebrew…",
    "Homebrew is downloading nit 1.2.0…",
    "Installing nit 1.2.0…",
    "Restarting…",
  ]);
});

test("Update pressed before this page heard the offer asks the server, and starts the update", async () => {
  let posts = 0;
  const early = setUp({
    getStatus: async () => status(null),
    postUpdate: () => Effect.sync(() => posts++),
  });
  await early.service.startUpdate();
  expect(posts).toBe(1);
  expect(early.offer()?.latest).toBe("1.3.0");
  expect(early.state.updating?.stage).toBe("start");

  const none = setUp({ getStatus: async () => status(null, null) });
  await none.service.startUpdate();
  expect(none.state.updateFailed).toBe("nit didn't find the newer release. Try again in a minute.");
});

test("Update pressed twice asks the server once", async () => {
  let posts = 0;
  const { service } = setUp({
    postUpdate: () => Effect.sync(() => posts++),
  });
  service.handleUpdateFound(found);
  await Promise.all([service.startUpdate(), service.startUpdate()]);
  expect(posts).toBe(1);
});

test("an update goes on with the browser's own clock, which gives none", async () => {
  const { service, state } = setUp({ clock: undefined, postUpdate: () => Effect.void });
  service.handleUpdateFound(found);
  await service.startUpdate();
  expect(state.updating?.stage).toBe("start");
  service.handleFailure("disk full");
  expect(state.updateFailed).toBe("disk full");
});

test("an offer heard before the server was asked anything is asked for, and shows", async () => {
  let asked = 0;
  const { service, offer } = setUp(
    {
      getStatus: async () => {
        asked++;
        return status(null);
      },
    },
    { known: false },
  );
  // The page asks as it opens, just as the live connection tells it: one request serves both.
  const opening = service.loadStatus();
  service.handleUpdateFound(found);
  await opening;
  expect(offer()?.latest).toBe("1.3.0");
  expect(asked).toBe(1);
});

test("an offer goes once the server knows of no newer nit, and stays while nit can't be reached", async () => {
  let answer = async (): Promise<AboutNit> => status(null);
  const { service, offer } = setUp({ getStatus: () => answer() });
  await service.loadStatus();
  expect(offer()?.latest).toBe("1.3.0");
  answer = async () => {
    throw new Error("nit is away");
  };
  await service.loadStatus();
  expect(offer()?.latest).toBe("1.3.0");
  answer = async () => status(null, null);
  await service.loadStatus();
  expect(offer()).toBeNull();
});
