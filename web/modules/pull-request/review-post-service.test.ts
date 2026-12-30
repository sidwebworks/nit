import { expect, test } from "bun:test";
import { Effect } from "effect";
import { noop } from "~/shared/lib/lifecycle";
import type { PostResult } from "~/shared/server/answers";
import { Refused, Unsure } from "~/shared/server/answers";
import type { GitHubState } from "~/shared/server/github";
import type { Draft } from "~/shared/server/wire";
import { fakeToasts } from "~/shared/services/fake-toasts";
import { NotificationService } from "~/shared/services/notification-service";
import { Store } from "~/shared/state/service";
import type { State } from "~/shared/state/state";
import { NOTHING_POSTED, type Post } from "~/shared/state/state";
import { keyLabel } from "~/ui/keys";
import {
  canPostNow,
  onPullRequest,
  type ReviewPostApi,
  ReviewPostService,
  type ReviewPostSlice,
} from "./review-post-service";

const draft = (id: string, body = "b") => ({ id, body, suggestion: null, path: "a.ts" }) as unknown as Draft;
const ready = { status: "ready", pr: { number: 7 }, viewer: "me" } as unknown as GitHubState;
const result = (r: Partial<PostResult>): PostResult => ({
  url: null,
  posted: [],
  asFileComments: [],
  failed: [],
  unchecked: [],
  submitError: null,
  ...r,
});

/** GitHub's answer; one that throws is a refusal, or no answer at all when it throws `Unsure`. */
type Answer = () => Promise<PostResult>;
const refusal = (why: string) => new Refused(why, "POST /api/github/review", 502);
const lost = () => new Unsure({ asked: "POST /api/github/review", cause: new TypeError("Failed to fetch") });
const notPosted = (why: string) => ({ said: "Not posted.", why });
const going = (sending: Post["sending"]) => ({ post: { ...NOTHING_POSTED, sending } });
/** Waits until `ready`, a few turns of the page's work at a time. */
async function until(ready: () => boolean) {
  for (let turns = 0; !ready() && turns < 200; turns++) await new Promise((done) => setImmediate(done));
  expect(ready()).toBe(true);
}

function setUp(answer: Answer, github: GitHubState = ready, saved = "") {
  const { manager, titles: toasts } = fakeToasts();
  const store = new Store<ReviewPostSlice>({
    reviewSummary: "",
    reviewVerdict: "COMMENT",
    post: NOTHING_POSTED,
    github,
    drafts: [draft("a"), draft("b")],
    editing: null,
  });
  const sent: unknown[][] = [];
  const api = {
    postReview: (...args: Parameters<ReviewPostApi["postReview"]>) => {
      sent.push(args);
      return Effect.tryPromise({ try: answer, catch: (e) => e as Refused | Unsure });
    },
  } as ReviewPostApi;
  let stored = saved;
  const moved: string[][] = [];
  /** Each composer closed, and whether what it said was kept. */
  const finished: boolean[] = [];
  const drafts = {
    readyToPost: async (only?: string[]) => only ?? ["a", "b"],
    finishEditing: (keep?: boolean) => void finished.push(!!keep),
  };
  const loads: string[] = [];
  /** What reading the review and the pull request again does. */
  const readBack = { review: async () => {}, pullRequest: async () => {} };
  const service = new ReviewPostService(
    store,
    api,
    drafts,
    {
      loadReview: async () => {
        loads.push("review");
        await readBack.review();
      },
    },
    {
      loadPullRequest: async () => {
        loads.push("pr");
        await readBack.pullRequest();
      },
    },
    new NotificationService(manager),
    {
      read: () => stored,
      write: (t) => {
        stored = t;
      },
    },
    (id) => ({ read: () => "", write: (t) => void moved.push([id, t]) }),
  );
  return { service, store, toasts, sent, loads, readBack, moved, finished, stored: () => stored };
}

test("comment now posts that one comment alone, with no verdict", async () => {
  const { service, store, toasts, sent, loads } = setUp(async () => result({ posted: ["a"], url: "u" }));
  await service.commentNow("a");
  expect(sent).toEqual([["COMMENT", "", ["a"], true]]);
  expect(store.get().post.refused).toEqual({});
  // The thread loads before the pending card goes, so the comment is never nowhere.
  expect(loads).toEqual(["pr", "review"]);
  expect(toasts).toEqual(["Comment posted"]);
});

test("a comment GitHub doesn't take stays pending with the reason, and a retry clears it", async () => {
  let refuse = true;
  const { service, store } = setUp(async () =>
    refuse ? result({ failed: [{ id: "a", error: "line must be part of the diff" }] }) : result({ posted: ["a"] }),
  );
  await service.commentNow("a");
  expect(store.get().post.refused).toEqual({ a: notPosted("line must be part of the diff") });
  expect(store.get().drafts.map((d) => d.id)).toEqual(["a", "b"]);
  refuse = false;
  await service.commentNow("a");
  expect(store.get().post.refused).toEqual({});
});

test("a comment GitHub holds in a pending review isn't called posted: the review offers to submit it", async () => {
  const { service, store, toasts } = setUp(async () => result({ posted: ["a"], submitError: "Something went wrong" }));
  await service.commentNow("a");
  expect(store.get().post.held).toBe(true);
  expect(store.get().post.refused).toEqual({});
  expect(toasts).toEqual([
    `GitHub has your comment in a pending review, but didn't publish it: Something went wrong Submit your review (${keyLabel("Mod+Shift+Enter")}) to publish it.`,
  ]);
});

test("a network failure on comment now keeps the comment, with why", async () => {
  const { service, store } = setUp(async () => {
    throw refusal("You have a pending review on GitHub with 2 comments");
  });
  await service.commentNow("a");
  expect(store.get().post.refused["a"]).toEqual(notPosted("You have a pending review on GitHub with 2 comments"));
});

test("without a sign-in nothing is sent: the comment is pending, with the reason's first sentence", async () => {
  const { service, store, sent } = setUp(async () => result({}), {
    status: "unavailable",
    reason: "Not signed in to GitHub. The diff, your notes… work by git alone.",
    signedOut: true,
    unanswered: false,
  });
  await service.commentNow("a");
  expect(sent).toEqual([]);
  expect(store.get().post.refused["a"]).toEqual(notPosted("Not signed in to GitHub."));
});

test("submit posts every pending comment with the summary and verdict, then starts a new review", async () => {
  const { service, store, sent, toasts, stored } = setUp(async () => result({ posted: ["a", "b"], url: "u" }));
  service.setSummary("Looks good");
  service.setVerdict("APPROVE");
  expect(stored()).toBe("Looks good");
  await service.submit();
  expect(sent).toEqual([["APPROVE", "Looks good", ["a", "b"], false]]);
  expect(store.get()).toMatchObject({ reviewSummary: "", reviewVerdict: "COMMENT", post: NOTHING_POSTED });
  expect(stored()).toBe("");
  expect(toasts).toEqual(["Review posted on #7"]);
});

test("a verdict picked on your own pull request posts as a comment", async () => {
  const own = { ...ready, author: { login: "me" } } as unknown as GitHubState;
  const { service, sent } = setUp(async () => result({ posted: ["a", "b"] }), own);
  service.setVerdict("APPROVE");
  await service.submit();
  expect(sent).toEqual([["COMMENT", "", ["a", "b"], false]]);
});

test("a verdict GitHub refuses leaves the comments waiting there, and the summary as written", async () => {
  const { service, store } = setUp(async () => result({ posted: ["a", "b"], submitError: "Can not approve your own" }));
  service.setSummary("s");
  service.setVerdict("APPROVE");
  await service.submit();
  expect(store.get()).toMatchObject({ post: { held: true }, reviewSummary: "s", reviewVerdict: "APPROVE" });
  expect(store.get().post.notPosted?.said).toBe("Not published.");
});

test("a review that doesn't post says why in the box, keeps the summary, and the next try clears it", async () => {
  let refuse = true;
  const { service, store, toasts } = setUp(async () => {
    if (refuse) throw refusal("GitHub said this token can't review here.");
    return result({ posted: ["a"], url: "u" });
  });
  service.setSummary("Reads well");
  await service.submit();
  expect(store.get().post.notPosted).toEqual({
    said: "Not posted.",
    why: "GitHub said this token can't review here. Your text is kept.",
  });
  expect(store.get().reviewSummary).toBe("Reads well");
  expect(toasts).toEqual([]);
  refuse = false;
  await service.submit();
  expect(store.get().post.notPosted).toBeNull();
  expect(toasts).toEqual(["Review posted on #7"]);
});

test("submitting without GitHub says so in the box, with a way to sign in", async () => {
  const { service, store, sent, toasts } = setUp(async () => result({ posted: ["a"] }), {
    status: "unavailable",
    reason: "Not signed in to GitHub.",
  } as GitHubState);
  await service.submit();
  expect(sent).toEqual([]);
  expect(store.get().post.notPosted).toEqual({ said: "Not posted.", why: "Not signed in to GitHub.", signIn: true });
  expect(toasts).toEqual([]);
});

test("an approval posts with no comments; a bare comment with nothing in it doesn't", async () => {
  const { service, store, sent } = setUp(async () => result({}));
  store.set({ drafts: [] });
  await service.submit();
  expect(sent).toEqual([]);
  service.setVerdict("APPROVE");
  await service.submit();
  expect(sent).toEqual([["APPROVE", "", ["a", "b"], false]]);
});

test("the summary goes to the same change's review on another base, and nothing is left behind", () => {
  const { service, moved, stored } = setUp(async () => result({}), ready, "Looks right");
  service.moveSummary("r2");
  expect([moved, stored()]).toEqual([[["r2", "Looks right"]], ""]);
  // None written: what may wait in the other review stays.
  const none = setUp(async () => result({}));
  none.service.moveSummary("r2");
  expect(none.moved).toEqual([]);
});

test("the summary saved in this browser comes back", () => {
  const { store } = setUp(async () => result({}), ready, "half written");
  expect(store.get().reviewSummary).toBe("half written");
});

test("a comment is pending only where nit can post it: a pull request it read, or one on GitHub a sign-in would read", () => {
  const web = (kind: string, pr: number | null) => ({ web: { kind, pr } }) as unknown as State["data"];
  const signedOut = { status: "unavailable", reason: "Not signed in to GitHub." } as State["github"];
  const ready = { status: "ready" } as State["github"];
  expect(onPullRequest({ github: ready, data: web("github", 7) })).toBe(true);
  expect(onPullRequest({ github: signedOut, data: web("github", 7) })).toBe(true);
  // nit doesn't post to GitLab, and a branch with no pull request has nowhere to post.
  expect(onPullRequest({ github: signedOut, data: web("gitlab", 7) })).toBe(false);
  expect(onPullRequest({ github: signedOut, data: web("github", null) })).toBe(false);
  // Posting one now needs the pull request read.
  expect(canPostNow({ github: ready })).toBe(true);
  expect(canPostNow({ github: signedOut })).toBe(false);
});

test("one post goes at a time: a comment and the review can't both send it", async () => {
  // The first post stays on its way until `land` is called.
  let land = noop;
  const { service, sent } = setUp(
    () =>
      new Promise<PostResult>((done) => {
        land = () => done(result({ posted: ["a", "b"], url: "u" }));
      }),
  );
  const review = service.submit();
  await until(() => sent.length === 1);
  // The review is posting: the card's own send does nothing.
  await service.commentNow("a");
  expect(sent).toHaveLength(1);
  land();
  await review;

  const comment = service.commentNow("a");
  await until(() => sent.length === 2);
  // A comment is posting: the review waits its turn.
  await service.submit();
  expect(sent).toHaveLength(2);
  land();
  await comment;
});

test("comment now while another post is on its way leaves its composer open, and sends nothing", async () => {
  const { service, store, sent, finished } = setUp(async () => result({ posted: ["a"] }));
  store.set({ editing: "a", ...going({ comment: "b" }) });
  await service.commentNow("a");
  expect(finished).toEqual([]);
  expect(sent).toEqual([]);
  store.set({ post: NOTHING_POSTED });
  await service.commentNow("a");
  expect(finished).toEqual([true]);
  expect(sent).toHaveLength(1);
});

test("a review that left comments behind doesn't send its summary and verdict again", async () => {
  let posts = 0;
  const { service, store, sent } = setUp(async () =>
    posts++ === 0
      ? result({ posted: ["a"], failed: [{ id: "b", error: "This line isn't in the diff" }], url: "u" })
      : result({ posted: ["b"], url: "u" }),
  );
  service.setSummary("Looks good");
  service.setVerdict("APPROVE");
  await service.submit();
  // The approval and its summary are up with the comment that posted.
  expect(store.get()).toMatchObject({ reviewSummary: "", reviewVerdict: "COMMENT" });
  expect(store.get().post.refused["b"]).toEqual(notPosted("This line isn't in the diff"));
  expect(store.get().post.notPosted?.said).toBe("1 of 2 comments didn't post.");
  store.set({ drafts: [draft("b")] });
  await service.submit();
  // The comment left behind goes as a plain comment, with nothing said twice.
  expect(sent[1]?.slice(0, 2)).toEqual(["COMMENT", ""]);
});

test("comments on lines nit couldn't check stay pending, offering a fetch, and the rest post once", async () => {
  const why =
    "nit couldn't fetch the pull request's newest commit, 0123abc, so it couldn't check this comment's lines against it.";
  let posts = 0;
  const { service, store, sent } = setUp(async () =>
    posts++ === 0
      ? result({ posted: ["a"], unchecked: [{ id: "b", error: why }], url: "u" })
      : result({ posted: ["b"] }),
  );
  service.setSummary("Looks good");
  await service.submit();
  expect(store.get().post.refused).toEqual({ b: { said: "Not sent.", why, fetch: true } });
  expect(store.get().post.notPosted).toEqual({
    said: "1 of 2 comments didn't post.",
    why: "nit couldn't check its lines against the pull request's newest commit, so it's still pending. Fetch and try again.",
  });
  // The summary went with the comment that posted.
  expect(store.get().reviewSummary).toBe("");
  // Fetch and try again: that comment alone, and it clears.
  await service.commentNow("b");
  expect(sent[1]).toEqual(["COMMENT", "", ["b"], true]);
  expect(store.get().post.refused).toEqual({});
});

test("a comment posted alone whose lines couldn't be checked stays pending, offering a fetch", async () => {
  const why =
    "GitHub didn't say which commit the pull request is at now, so nit couldn't check this comment's lines against it.";
  const { service, store } = setUp(async () => result({ unchecked: [{ id: "a", error: why }] }));
  await service.commentNow("a");
  expect(store.get().post.refused).toEqual({ a: { said: "Not sent.", why, fetch: true } });
  expect(store.get().drafts.map((d) => d.id)).toEqual(["a", "b"]);
});

test("a retry looks for GitHub again before it says why not", async () => {
  const unreachable = { status: "unavailable", reason: "GitHub didn't answer." } as GitHubState;
  const { service, store, sent, loads } = setUp(async () => result({ posted: ["a"], url: "u" }), unreachable);
  await service.commentNow("a");
  expect(loads).toEqual(["pr"]);
  expect(sent).toEqual([]);
  expect(store.get().post.refused["a"]).toEqual(notPosted("GitHub didn't answer."));
  // GitHub is back by the retry: the reload finds it, and the comment goes.
  store.set({ github: ready });
  await service.commentNow("a");
  expect(sent).toEqual([["COMMENT", "", ["a"], true]]);
});

test("a summary and verdict changed while the review posts are kept for the next", async () => {
  let answer = (_: PostResult) => {};
  const { service, store, sent } = setUp(
    () =>
      new Promise((resolve) => {
        answer = resolve;
      }),
  );
  service.setSummary("First");
  const posting = service.submit();
  await until(() => sent.length === 1);
  service.setSummary("First, and more");
  service.setVerdict("APPROVE");
  answer(result({ posted: ["a", "b"] }));
  await posting;
  expect(store.get()).toMatchObject({ reviewSummary: "First, and more", reviewVerdict: "APPROVE" });
});

const withReview = (url: string) => ({ ...ready, myReview: { state: "COMMENTED", at: 1, url } }) as GitHubState;

test("a connection lost while the review posts isn't called a failure: it says to look first, and keeps the text", async () => {
  const { service, store, toasts } = setUp(() => Promise.reject(lost()), withReview("old"));
  service.setSummary("Reads well");
  await service.submit();
  expect(store.get().post.notPosted?.said).toBe("This may have posted.");
  expect(store.get().post.notPosted?.why).toContain("Check the pull request before you try again. Your text is kept.");
  expect(store.get().reviewSummary).toBe("Reads well");
  expect(toasts).toEqual([]);
});

test("a connection lost after GitHub took the review: nit finds it there, and it counts as posted", async () => {
  const { service, store, sent, toasts, readBack } = setUp(() => Promise.reject(lost()), withReview("old"));
  readBack.pullRequest = async () => store.set({ github: withReview("new") });
  service.setSummary("Reads well");
  await service.submit();
  expect(store.get()).toMatchObject({ reviewSummary: "", post: NOTHING_POSTED });
  expect(toasts).toEqual(["Review posted on #7"]);
  expect(sent).toHaveLength(1);
});

test("a comment whose connection was lost says to look first, or is posted when nit finds it", async () => {
  const { service, store, toasts, readBack } = setUp(() => Promise.reject(lost()), withReview("old"));
  await service.commentNow("a");
  expect(store.get().post.refused["a"]?.said).toBe("This may have posted.");
  readBack.pullRequest = async () => store.set({ github: withReview("new") });
  await service.commentNow("a");
  expect(store.get().post.refused).toEqual({});
  expect(toasts).toEqual(["Comment posted"]);
});

test("a review that posted isn't called a failure when the page can't be read again", async () => {
  const { service, store, toasts, readBack } = setUp(async () => result({ posted: ["a", "b"] }));
  readBack.review = readBack.pullRequest = () => Promise.reject(new Error("no"));
  await service.submit();
  expect(store.get().post).toEqual(NOTHING_POSTED);
  expect(toasts).toEqual(["Review posted on #7"]);
});

test("the same click twice sends the review once", async () => {
  const { service, sent } = setUp(async () => result({ posted: ["a", "b"] }));
  await Promise.all([service.submit(), service.submit()]);
  expect(sent).toHaveLength(1);
});

test("disposing stops the post actor so a later submit sends nothing", async () => {
  const { service, store, sent } = setUp(async () => result({ posted: ["a", "b"] }));
  service.dispose();
  await service.submit();
  expect(sent).toEqual([]);
  expect(store.get().post).toEqual(NOTHING_POSTED);
  expect(() => service.dispose()).not.toThrow();
});

test("a review of yours from before, read only now, isn't taken for the comment whose answer was lost", async () => {
  const unreachable = { status: "unavailable", reason: "GitHub didn't answer." } as GitHubState;
  const { service, store, readBack, toasts } = setUp(() => Promise.reject(lost()), unreachable);
  readBack.pullRequest = async () => store.set({ github: withReview("old") });
  await service.commentNow("a");
  expect(store.get().post.refused["a"]?.said).toBe("This may have posted.");
  expect(toasts).toEqual([]);
});
