import { Effect } from "effect";
import { createActor, createAsyncLogic, waitFor } from "xstate";
import { isYours } from "~/modules/comments/drafts";
import { type IDraftsService, NotSaved } from "~/modules/comments/drafts-service";
import type { IReviewService } from "~/modules/review/review-service";
import { Disposable, noop, toDisposable } from "~/shared/lib/lifecycle";
import type { Kept } from "~/shared/lib/storage";
import { counted } from "~/shared/lib/words";
import type { PostResult, Refused, Unsure } from "~/shared/server/answers";
import type { api } from "~/shared/server/api";
import type { MyReview, ReviewEvent } from "~/shared/server/github";
import type { INotificationService } from "~/shared/services/notification-service";
import type { IStore } from "~/shared/state/service";
import { createServiceId } from "~/shared/state/service";
import { type NotPosted, type ReadyGitHub, readyGitHub, type State } from "~/shared/state/state";
import { keyLabel } from "~/ui/keys";
import type { IGitHubService } from "./github-service";
import { type CommentOutcome, isPosting, type ReviewOutcome, reviewPostMachine } from "./review-post-machine";

/** The store's fields this service owns (the review being written), and what it reads. */
export type ReviewPostSlice = Pick<
  State,
  "reviewSummary" | "reviewVerdict" | "post" | "github" | "drafts" | "editing"
> &
  Partial<Pick<State, "submitOpen">>;

/**
 * Posting to the pull request, the way GitHub does it: a comment now, on its own, or every
 * pending comment together as a review with a summary and a verdict. The review sheet and the
 * pull request panel share one review in progress: its summary, its verdict, whether it posts.
 */
export interface IReviewPostService {
  setSummary(text: string): void;
  setVerdict(event: ReviewEvent): void;
  /** The summary you are writing goes to the review `id`, of the same change on another base. */
  moveSummary(id: string): void;
  /**
   * Posts this one comment at once. One that doesn't post stays pending with the reason
   * (`post.refused`), to retry or to post with the review; its text is never lost.
   */
  commentNow(id: string): Promise<void>;
  /** Posts the pending comments, the summary and the verdict as one review. */
  submit(): Promise<void>;
}

export const IReviewPostService = createServiceId<IReviewPostService>("reviewPostService");

/** What the service asks of nit's server. */
export type ReviewPostApi = Pick<typeof api, "postReview">;

/** Where the summary is kept while you write it, so a reload doesn't lose it. */
export type SummaryStore = { read(): string; write(text: string): void };

/** The summary kept in this browser, by review. */
export function browserSummaryStore(kept: Kept, key: string): SummaryStore {
  return {
    read: () => kept.read(key) ?? "",
    write: (text) => kept.keep(key, text || null),
  };
}

/**
 * The review is on a pull request nit posts to: one it has read, or one on GitHub that git found
 * and a sign-in would read. A comment there is pending until it posts. On a host nit can't post
 * to (GitLab, Gitea, Bitbucket) a comment is a draft, as in a local review.
 */
export const onPullRequest = (s: Pick<State, "github" | "data">) =>
  readyGitHub(s) !== null || (!!s.data?.web?.pr && s.data.web.kind === "github");

/** nit has read the pull request, so a comment can post on its own now. */
export const canPostNow = (s: Pick<State, "github">) => readyGitHub(s) !== null;

/** The pull request's author is you: GitHub takes only a comment from its author. */
export const ownPullRequest = (gh: ReadyGitHub) => !!gh.author && gh.author.login === gh.viewer;

/**
 * What submitting would post: the verdict (only a comment on your own pull request, whatever was
 * picked before), how many of your comments, and whether that is nothing at all.
 */
export function whatPosts(s: Pick<State, "drafts" | "post" | "reviewSummary" | "reviewVerdict" | "github">) {
  const gh = readyGitHub(s);
  const event: ReviewEvent = gh && ownPullRequest(gh) ? "COMMENT" : s.reviewVerdict;
  const count = s.drafts.filter(isYours).length;
  const nothing = !count && !s.post.held && !s.reviewSummary.trim() && event === "COMMENT";
  return { event, count, nothing };
}

/** How long a post waits for the pull request to be read again before it goes on without it. */
const RELOAD_WAIT = "5 seconds";

const failed = (why: string, signIn?: true) =>
  ({ type: "failed", notPosted: { said: "Not posted.", why, ...(signIn ? { signIn } : {}) } }) as const;

/** Not sent: its lines couldn't be checked against the pull request's newest commit, which a retry fetches. */
const unchecked = (why: string): NotPosted => ({ said: "Not sent.", why, fetch: true });

/**
 * The comments a review that posted left behind, each with its reason, and what the box says of
 * them; `null` when it left none.
 */
function leftBehind(result: PostResult) {
  const failed: Record<string, NotPosted> = {
    ...Object.fromEntries(result.failed.map((f) => [f.id, { said: "Not posted.", why: f.error }])),
    ...Object.fromEntries(result.unchecked.map((u) => [u.id, unchecked(u.error)])),
  };
  const left = Object.keys(failed).length;
  if (!left) return null;
  const said = `${left} of ${counted(left + result.posted.length, "comment")} didn't post.`;
  const one = left === 1;
  const why = result.failed.length
    ? `${one ? "It's" : "They're"} still pending, ${one ? "saying" : "each saying"} why.`
    : `nit couldn't check ${one ? "its lines" : "their lines"} against the pull request's newest commit, so ${one ? "it's" : "they're"} still pending. Fetch and try again.`;
  return { notPosted: { said, why }, failed };
}

const UNSURE: NotPosted = {
  said: "This may have posted.",
  why: "nit lost the connection before GitHub's answer came back. Check the pull request before you try again.",
};

/** Your last review on GitHub, as the page last read it. */
const lastReview = (s: Pick<State, "github">): MyReview | null => readyGitHub(s)?.myReview ?? null;

export class ReviewPostService extends Disposable implements IReviewPostService {
  /** One post at a time, and what became of the last (`review-post-machine.ts`). */
  private readonly postActor = createActor(
    reviewPostMachine.provide({
      actors: {
        sendReview: createAsyncLogic<ReviewOutcome>({
          run: ({ signal }) => Effect.runPromise(this.sendReview(), { signal }),
        }),
        sendComment: createAsyncLogic<CommentOutcome, { id: string }>({
          run: ({ input, signal }) => Effect.runPromise(this.sendComment(input.id), { signal }),
        }),
      },
    }),
  );

  constructor(
    private readonly state: IStore<ReviewPostSlice>,
    private readonly api: ReviewPostApi,
    private readonly drafts: Pick<IDraftsService, "readyToPost" | "finishEditing">,
    private readonly review: Pick<IReviewService, "loadReview">,
    private readonly gitHub: Pick<IGitHubService, "loadPullRequest">,
    private readonly notifications: INotificationService,
    private readonly summary: SummaryStore,
    private readonly summaryOf: (id: string) => SummaryStore,
    /** A review was posted whole. */
    private readonly onDidPost: () => void = noop,
  ) {
    super();
    const saved = summary.read();
    if (saved) state.set({ reviewSummary: saved });
    const subscription = this.postActor.subscribe(({ value, context }) => {
      const { notPosted, held, refused, comment } = context;
      const sending = value === "sendingReview" ? "review" : value === "sendingComment" ? { comment } : null;
      state.set({ post: { sending, notPosted, held, refused } });
    });
    this.register(
      toDisposable(() => {
        subscription.unsubscribe();
        this.postActor.stop();
      }),
    );
    this.postActor.start();
  }

  setSummary(text: string) {
    this.state.set({ reviewSummary: text });
    this.summary.write(text);
  }

  setVerdict(event: ReviewEvent) {
    this.state.set({ reviewVerdict: event });
  }

  moveSummary(id: string) {
    const text = this.state.get().reviewSummary;
    if (!text) return;
    this.summaryOf(id).write(text);
    this.summary.write("");
  }

  async commentNow(id: string) {
    // One post at a time: a comment sent while the review (or another comment) is on its way
    // could reach GitHub twice. Its composer stays open meanwhile; the buttons and keys wait too.
    if (isPosting(this.state.get())) return;
    if (this.state.get().editing === id) this.drafts.finishEditing(true);
    const draft = this.state.get().drafts.find((d) => d.id === id);
    // Left empty, finishing removed it: nothing to post.
    if (!draft || !isYours(draft)) return;
    this.postActor.send({ type: "COMMENT", id });
    await this.settled();
  }

  async submit() {
    const s = this.state.get();
    if (isPosting(s) || (whatPosts(s).nothing && canPostNow(s))) return;
    // A composer left open posts as it stands: what is typed after would be a second comment.
    if (canPostNow(s)) this.drafts.finishEditing();
    this.postActor.send({ type: "SUBMIT" });
    await this.settled();
  }

  private settled() {
    return waitFor(this.postActor, (now) => now.matches("idle"));
  }

  /** Reads the pull request again, for as long as a post waits for it. */
  private readonly readPullRequest = Effect.tryPromise(() => this.gitHub.loadPullRequest(true)).pipe(
    Effect.timeoutOption(RELOAD_WAIT),
    Effect.ignore,
  );

  /** The comments on screen, saved as they stand: nit posts those, not whatever it holds. */
  private saved(only?: string[]) {
    return Effect.tryPromise({ try: () => this.drafts.readyToPost(only), catch: () => new NotSaved() });
  }

  /**
   * The threads first, then the pending cards go: no moment with a comment nowhere. Not for long,
   * and a read that fails is no failure to post: GitHub has it already.
   */
  private readonly readBack = Effect.suspend(() =>
    this.readPullRequest.pipe(Effect.andThen(Effect.tryPromise(() => this.review.loadReview()).pipe(Effect.ignore))),
  );

  /**
   * Sends to GitHub. When no answer comes back, a review of yours that wasn't there just before is
   * this one, posted; with none to see it stays `Unsure`.
   */
  private send(event: ReviewEvent, summary: string, ids: string[], single = false) {
    return Effect.suspend(() => {
      const before = lastReview(this.state.get());
      return this.api.postReview(event, summary, ids, single).pipe(
        Effect.tap(() => this.readBack),
        Effect.catchTag("Unsure", (unsure) =>
          this.readBack.pipe(
            Effect.flatMap(() => {
              const now = lastReview(this.state.get());
              if (!now || now.url === before?.url) return Effect.fail(unsure);
              return Effect.succeed<PostResult>({
                url: now.url,
                posted: ids,
                asFileComments: [],
                failed: [],
                unchecked: [],
              });
            }),
          ),
        ),
      );
    });
  }

  /** Posts one comment on its own. Whatever goes wrong is an outcome: it has no other way to fail. */
  private sendComment(id: string): Effect.Effect<CommentOutcome> {
    const self = this;
    return Effect.gen(function* (): Effect.fn.Return<CommentOutcome, NotSaved | Refused | Unsure> {
      // GitHub didn't answer a moment ago, or this is a retry: look once more before saying why not.
      if (!canPostNow(self.state.get())) yield* self.readPullRequest;
      const gh = self.state.get().github;
      // The card says why: the reason's first sentence is enough there.
      if (gh?.status === "unavailable") return failed(gh.reason.match(/^.*?[.!?](?=\s|$)/)?.[0] ?? gh.reason);
      if (gh?.status !== "ready") return failed("nit hasn't reached GitHub yet.");

      const [saved] = yield* self.saved([id]);
      if (!saved) return { type: "posted" }; // deleted meanwhile: nothing to post
      const result = yield* self.send("COMMENT", "", [saved], true);
      if (!result.posted.includes(id)) {
        const kept = result.unchecked.find((u) => u.id === id);
        if (kept) return { type: "failed", notPosted: unchecked(kept.error) };
        const why = result.failed.find((f) => f.id === id)?.error;
        return failed(why ?? result.submitError ?? "GitHub didn't take it.");
      }
      if (result.submitError) {
        self.notifications.error(
          `GitHub has your comment in a pending review, but didn't publish it: ${result.submitError} Submit your review (${keyLabel("Mod+Shift+Enter")}) to publish it.`,
        );
        return { type: "held" };
      }
      const asFile = result.asFileComments.length > 0;
      self.sayPosted(result, asFile ? "Comment posted, as a file comment that names the line" : "Comment posted");
      return { type: "posted" };
    }).pipe(
      Effect.catchTags({
        NotSaved: () =>
          Effect.succeed(failed("nit couldn't save the comment, so it wasn't posted. Is nit still running?")),
        Refused: (e) => Effect.succeed(failed(e.message)),
        Unsure: () => Effect.succeed({ type: "failed" as const, notPosted: UNSURE }),
      }),
    );
  }

  /** Posts the review. Whatever goes wrong is an outcome: it has no other way to fail. */
  private sendReview(): Effect.Effect<ReviewOutcome> {
    const self = this;
    const s = this.state.get();
    const { github: gh, reviewSummary } = s;
    const { event } = whatPosts(s);
    // What the box says stays the box's: the summary as typed is never cleared by a failure.
    const kept = reviewSummary.trim() ? " Your text is kept." : "";
    if (gh?.status !== "ready") {
      const why = gh?.status === "unavailable" ? gh.reason : "nit hasn't reached GitHub yet.";
      return Effect.succeed(failed(`${why}${kept}`, true));
    }
    return Effect.gen(function* (): Effect.fn.Return<ReviewOutcome, NotSaved | Refused | Unsure> {
      const ids = yield* self.saved();
      const result = yield* self.send(event, reviewSummary, ids);
      if (result.submitError) {
        const why = `GitHub holds your comments in a pending review: ${result.submitError} Pick another verdict and submit again.`;
        return { type: "held", notPosted: { said: "Not published.", why } };
      }
      // What GitHub took is up, summary and verdict with it: they are not sent a second time
      // with the comments that are left.
      self.clearPosted({ reviewSummary, reviewVerdict: s.reviewVerdict });
      const left = leftBehind(result);
      if (left) return { type: "partly", ...left };
      self.state.set({ submitOpen: false });
      const asFiles = result.asFileComments.length;
      self.sayPosted(
        result,
        asFiles ? `Review posted · ${asFiles} as file comments` : `Review posted on #${gh.pr.number}`,
      );
      self.onDidPost();
      return { type: "posted" };
    }).pipe(
      Effect.catchTags({
        NotSaved: () =>
          Effect.succeed(
            failed(`nit couldn't save your comments, so nothing was posted. Is nit still running?${kept}`),
          ),
        Refused: (e) => Effect.succeed(failed(`${e.message}${kept}`)),
        Unsure: () =>
          Effect.succeed({ type: "failed" as const, notPosted: { ...UNSURE, why: `${UNSURE.why}${kept}` } }),
      }),
    );
  }

  /** The summary and the verdict that were posted go; what was written since is yours to post. */
  private clearPosted(posted: Pick<ReviewPostSlice, "reviewSummary" | "reviewVerdict">) {
    const now = this.state.get();
    if (now.reviewSummary === posted.reviewSummary) this.setSummary("");
    if (now.reviewVerdict === posted.reviewVerdict) this.state.set({ reviewVerdict: "COMMENT" });
  }

  private sayPosted({ url }: Pick<PostResult, "url">, said: string) {
    this.notifications.notify(
      said,
      url ? { label: "Open", run: () => window.open(url, "_blank", "noopener") } : undefined,
    );
  }
}
