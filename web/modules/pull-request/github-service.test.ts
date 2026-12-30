import { expect, test } from "bun:test";
import type { GitHubState, Thread } from "~/shared/server/github";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import { type GitHubApi, GitHubService, type GitHubSlice } from "./github-service";

const thread = (id: string, resolved = false) =>
  ({ id, resolved, comments: [{ id: `${id}-c1`, author: "ana" }] }) as unknown as Thread;
const ready = (threads: Thread[]) => ({ status: "ready", viewer: "me", threads }) as unknown as GitHubState;

function setUp(resolve: () => Promise<unknown>, github = async () => ready([])) {
  const { manager, toasts } = fakeToasts();
  const store = new Store<GitHubSlice>({ github: ready([thread("t1")]), freshComments: new Set() });
  const api = {
    github,
    resolveThread: resolve,
  } as unknown as GitHubApi;
  return { gitHub: new GitHubService(store, api, new NotificationService(manager)), store, toasts };
}

const resolvedOf = (store: Store<GitHubSlice>) => {
  const github = store.get().github;
  return github?.status === "ready" ? (github.threads[0]?.resolved ?? null) : null;
};

test("resolving shows at once and goes back, with the reason, when GitHub refuses", async () => {
  const { gitHub, store, toasts } = setUp(async () => {
    throw new Error("not allowed");
  });
  const resolving = gitHub.setThreadResolved("t1", true);
  expect(resolvedOf(store)).toBe(true);
  await resolving;
  expect(resolvedOf(store)).toBe(false);
  expect(toasts.map((t) => [t.title, t.description])).toEqual([["GitHub didn't accept that", "not allowed"]]);
});

test("a load answered after a resolve or a newer load is dropped", async () => {
  const answers: PromiseWithResolvers<GitHubState>[] = [];
  const { gitHub, store } = setUp(
    async () => ({}),
    () => {
      const next = Promise.withResolvers<GitHubState>();
      answers.push(next);
      return next.promise;
    },
  );
  const resolveAt = (index: number, state: GitHubState) => {
    const answer = answers[index];
    if (!answer) throw new Error(`No answer ${index}`);
    answer.resolve(state);
  };
  const first = gitHub.loadPullRequest();
  await gitHub.setThreadResolved("t1", true);
  resolveAt(0, ready([thread("t1")]));
  await first;
  expect(resolvedOf(store)).toBe(true);
  const older = gitHub.loadPullRequest();
  const newer = gitHub.loadPullRequest();
  resolveAt(2, ready([thread("t1", true)]));
  resolveAt(1, ready([thread("t1")]));
  await Promise.all([older, newer]);
  expect(resolvedOf(store)).toBe(true);
});

test("Try again answers whether nit could ask, and a failure leaves the screen as it was", async () => {
  let reachable = false;
  const unavailable = { status: "unavailable", reason: "GitHub didn't answer." } as GitHubState;
  const { gitHub, store } = setUp(
    async () => ({}),
    async () => {
      if (!reachable) throw new Error("Failed to fetch");
      return unavailable;
    },
  );
  expect(await gitHub.checkPullRequest()).toBe(false);
  expect(store.get().github?.status).toBe("ready");
  reachable = true;
  expect(await gitHub.checkPullRequest()).toBe(true);
  expect(store.get().github).toEqual(unavailable);
});

test("a comment pushed while the page is open is new until its thread is looked at", () => {
  const { gitHub, store } = setUp(async () => ({}));
  gitHub.applyLiveUpdate(
    ready([{ ...thread("t1"), comments: [...thread("t1").comments, { id: "c2", author: "bo" }] } as Thread]),
  );
  expect([...store.get().freshComments]).toEqual(["c2"]);
  gitHub.markThreadSeen("t1");
  expect(store.get().freshComments.size).toBe(0);
});
