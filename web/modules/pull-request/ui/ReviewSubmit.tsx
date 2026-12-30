import type { ReactNode } from "react";
import { isYours } from "~/modules/comments/drafts";
import { ago } from "~/shared/lib/date";
import { counted } from "~/shared/lib/words";
import type { MyReview, ReviewEvent } from "~/shared/server/github";
import { openPluginSettings, showPane } from "~/shared/sheets";
import { useLastSeen } from "~/shared/state/last-seen";
import { useService } from "~/shared/state/service";
import { type ReadyGitHub, type State, useStore } from "~/shared/state/state";
import { Button, ButtonKey } from "~/ui/Button";
import { Choices } from "~/ui/Field";
import { ChatLines, CheckCircle, OpenNewWindow, WarningTriangle, XmarkCircle } from "~/ui/icons";
import { Tooltip } from "~/ui/Tooltip";
import { troubles, useMergeCheck } from "../merge-steps";
import { IReviewPostService, ownPullRequest, whatPosts } from "../review-post-service";

const VERDICTS: { value: ReviewEvent; label: string }[] = [
  { value: "COMMENT", label: "Comment" },
  { value: "APPROVE", label: "Approve" },
  { value: "REQUEST_CHANGES", label: "Request changes" },
];

/** How many of your comments a review would post: yours, with something in them. */
export function usePendingCount() {
  const lastSeen = useLastSeen();
  return useStore((s) => (s.data ? s.drafts.filter(isYours).length : (lastSeen?.pending ?? 0)));
}

/** What is wrong with the pull request, said beside the buttons that submit. */
export const useTroubles = (gh: ReadyGitHub) => troubles(gh, useMergeCheck());

/** Why Submit does nothing yet, or what holds the review: said on the button, not under it. */
function whyNot({ busy, waiting, nothing, own }: Record<"busy" | "waiting" | "nothing" | "own", boolean>) {
  if (busy) return "A comment is posting: submit once it is up";
  if (waiting) return "GitHub holds your comments in a pending review: submit with another verdict to publish them";
  if (!nothing) return null;
  return own ? "Write a summary to comment" : "Write a summary, or pick Approve or Request changes";
}

/** Not with Shift: that is the review sheet's own key, and it must not publish a review. */
const isSubmit = (e: React.KeyboardEvent) => (e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key === "Enter";

/**
 * Your review in progress, the same in the review sheet and the pull request panel: a summary, a
 * verdict, and Submit with the pending comments that go with it. ⌘↵ anywhere in it submits.
 */
export function ReviewSubmit({ gh, pending }: { gh: ReadyGitHub; pending?: ReactNode }) {
  const post = useService(IReviewPostService);
  const summary = useStore((s) => s.reviewSummary);
  const chosen = useStore((s) => s.reviewVerdict);
  const { sending, held: waiting, notPosted } = useStore((s) => s.post);
  const posting = sending === "review";
  // A comment posting on its own: the review waits its turn, so nothing reaches GitHub twice.
  const busy = sending !== null && !posting;
  const count = usePendingCount();
  const found = useTroubles(gh);
  const own = ownPullRequest(gh);
  const event = useStore((s) => whatPosts(s).event);
  const nothing = useStore((s) => whatPosts(s).nothing);
  const why = whyNot({ busy, waiting: !!waiting, nothing, own });
  const submit = () => void post.submit();
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: ⌘↵ submits from anywhere in the box
    <div
      className="space-y-2.5"
      onKeyDown={(e) => {
        if (!isSubmit(e)) return;
        e.preventDefault();
        e.stopPropagation();
        submit();
      }}
    >
      <textarea
        value={summary}
        onChange={(e) => post.setSummary(e.target.value)}
        placeholder="Leave a summary (optional)"
        aria-label="Review summary"
        rows={2}
        className="block max-h-48 min-h-[3.25rem] w-full resize-none [field-sizing:content] rounded-control bg-field px-3 py-2 text-body text-ink outline-none placeholder:text-ink-3 focus:shadow-focus-field"
      />
      <Choices
        name="verdict"
        label="Verdict"
        value={event}
        onChange={(v) => post.setVerdict(v)}
        options={VERDICTS.map((v) => ({ ...v, disabled: own && v.value !== "COMMENT" }))}
      />
      {found.length ? (
        <p className="flex items-center gap-1.5 text-caption text-orange-ink">
          <WarningTriangle width={14} height={14} className="shrink-0" />
          {found.join(" · ")}
        </p>
      ) : null}
      <div className="flex items-center gap-2">
        <p className="flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 text-caption text-ink-3">
          <span>{waiting ? "Held on GitHub" : count ? counted(count, "pending comment") : "No pending comments"}</span>
          {pending}
          {own ? (
            <Tooltip label="GitHub takes a comment from a pull request's author, not an approval or a request for changes">
              <span>· Your pull request: comment only</span>
            </Tooltip>
          ) : null}
        </p>
        <Tooltip label={why ?? "Post the summary, the verdict and every pending comment"} keys="Mod+Enter" side="top">
          <Button tone="primary" size="sm" onClick={submit} loading={posting} disabled={busy || nothing} explained>
            {notPosted ? "Try again" : "Submit review"} <ButtonKey tone="primary" k="Mod+Enter" />
          </Button>
        </Tooltip>
      </div>
      {own && chosen !== "COMMENT" ? <NotYours verdict={chosen} /> : null}
      {notPosted ? <NotSent reason={notPosted} /> : null}
    </div>
  );
}

/** A verdict picked elsewhere (the palette's Approve…) that your own pull request can't take. */
const NotYours = ({ verdict }: { verdict: "APPROVE" | "REQUEST_CHANGES" }) => (
  <output className="block text-caption text-pretty text-ink-2">
    {verdict === "APPROVE"
      ? "You can't approve your own pull request"
      : "You can't request changes on your own pull request"}
    : GitHub takes only a comment from its author.
  </output>
);

/** Why the review isn't on GitHub, and signing in when that is what is missing. */
function NotSent({ reason: notPosted }: { reason: NonNullable<State["post"]["notPosted"]> }) {
  return (
    <p role="alert" className="flex items-baseline gap-2 text-caption text-pretty text-ink-2">
      <span aria-hidden className="size-1.5 shrink-0 translate-y-[-1px] rounded-full bg-red" />
      <span>
        <span className="font-medium text-ink">{notPosted.said}</span> {notPosted.why}
        {notPosted.signIn ? (
          <>
            {" "}
            <button
              type="button"
              onClick={() => openPluginSettings("github")}
              className="text-accent-ink hover:underline"
            >
              Sign in
            </button>
          </>
        ) : null}
      </span>
    </p>
  );
}

const MINE: Record<MyReview["state"], { icon: ReactNode; said: string }> = {
  APPROVED: { icon: <CheckCircle width={14} height={14} className="text-green" />, said: "You approved" },
  CHANGES_REQUESTED: {
    icon: <XmarkCircle width={14} height={14} className="text-red" />,
    said: "You requested changes",
  },
  COMMENTED: { icon: <ChatLines width={14} height={14} className="text-ink-3" />, said: "You commented" },
  DISMISSED: {
    icon: <WarningTriangle width={14} height={14} className="text-orange" />,
    said: "Your review was dismissed",
  },
};

const DECISION = {
  APPROVED: { label: "Approved", dot: "bg-green" },
  CHANGES_REQUESTED: { label: "Changes requested", dot: "bg-red" },
  REVIEW_REQUIRED: { label: "Review required", dot: "bg-orange" },
} as const;

/** What the reviews add up to so far, where the branch's rules ask for them. */
export function Decision({ gh }: { gh: ReadyGitHub }) {
  const decision = gh.decision ? DECISION[gh.decision] : null;
  return decision ? (
    <span className="flex items-center gap-1.5 text-caption text-ink-2">
      <span className={`size-1.5 rounded-full ${decision.dot}`} aria-hidden />
      {decision.label}
    </span>
  ) : null;
}

/** Your last review on GitHub, linked to it. */
export function MyReviewLine({ gh }: { gh: ReadyGitHub }) {
  const mine = gh.myReview ? MINE[gh.myReview.state] : null;
  return (
    <div className="flex min-h-6 items-center text-body text-ink-2">
      {mine && gh.myReview ? (
        <a
          href={gh.myReview.url}
          target="_blank"
          rel="noreferrer noopener"
          className="flex items-center gap-1.5 rounded-control hover:text-ink"
        >
          {mine.icon}
          {mine.said}
          {gh.myReview.at ? <span className="text-ink-3">{ago(gh.myReview.at)}</span> : null}
          <OpenNewWindow width={12} height={12} className="text-ink-3" />
        </a>
      ) : (
        <span className="text-ink-3">You haven't reviewed it yet.</span>
      )}
    </div>
  );
}

/** From the panel to the comments it would post: the review sheet. */
export function ShowPending() {
  const count = usePendingCount();
  return count ? (
    <button type="button" onClick={() => showPane("comments")} className="text-accent-ink hover:underline">
      Show them
    </button>
  ) : null;
}
