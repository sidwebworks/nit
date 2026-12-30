import { openDocs } from "@docs/toc";
import { type ReactNode, useState } from "react";
import { CoReviewLine } from "~/modules/ai/ui/CoReviewCard";
import { ReadingList, ReadingListPlace } from "~/modules/files/ui/ReadingList";
import { Markdown } from "~/modules/markdown/ui/Markdown";
import { ago, clockOf } from "~/shared/lib/date";
import { counted } from "~/shared/lib/words";
import type { Check } from "~/shared/server/github";
import type { HostWeb } from "~/shared/server/wire";
import { appScheme, changeLink, hostName, nitLink } from "~/shared/services/host-links";
import { IClipboardService } from "~/shared/services/notification-service";
import { openPluginSettings, showPage } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { type ReadyGitHub, readyGitHub, type State, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { OneAsk } from "~/ui/EmptyState";
import { GitPullRequest, Help, InfoCircle, Link, OpenNewWindow, WarningTriangle, XmarkCircle } from "~/ui/icons";
import { MessageLine, MessageSlot } from "~/ui/Message";
import { Tooltip } from "~/ui/Tooltip";
import { IGitHubService } from "../github-service";
import { MergeTrack } from "./MergeTrack";

/** The one dot the header shows: red if anything failed, amber while anything runs, else green. */
function overall(checks: Check[]): Check["state"] | null {
  if (!checks.length) return null;
  if (checks.some((c) => c.state === "failure")) return "failure";
  if (checks.some((c) => c.state === "pending")) return "pending";
  return checks.some((c) => c.state === "success") ? "success" : "neutral";
}

const DOT: Record<Check["state"], string> = {
  failure: "bg-red",
  pending: "bg-orange",
  success: "bg-green",
  neutral: "bg-ink-3",
};

/** What the open pull request's dot says, in its tooltip. */
const CHECKS: Record<Check["state"], string> = {
  failure: "checks failed",
  pending: "checks running",
  success: "checks passed",
  neutral: "checks finished",
};

const PR_STATE = {
  OPEN: { label: "Open", tone: "text-green-ink" },
  DRAFT: { label: "Draft", tone: "text-ink-2" },
  MERGED: { label: "Merged", tone: "text-accent-ink" },
  CLOSED: { label: "Closed", tone: "text-red-ink" },
} as const;

/**
 * The pull request this review is for, from the file list's header: a dot for its checks while it
 * is open, else whether it was merged, closed or is a draft; and the drawer with what the author
 * wrote and the checks.
 */
export function PullRequestButton() {
  const gh = useStore(readyGitHub);
  const assumed = useStore((s) => (s.data?.baseAssumed ? s.data : null));
  const known = useStore((s) => s.data?.web?.pr ?? null);
  if (!gh) {
    if (assumed?.web?.pr) return <AssumedBase number={assumed.web.pr} base={assumed.base} />;
    return known ? <UnreadPullRequest number={known} /> : null;
  }
  return <Standing gh={gh} />;
}

const kindOf = (gh: ReadyGitHub) =>
  gh.draft && gh.pr.state === "OPEN" ? "DRAFT" : (gh.pr.state as keyof typeof PR_STATE);

/**
 * An open pull request leads with its checks; any other says what it is, so a merged one never
 * passes for open.
 */
function Standing({ gh }: { gh: ReadyGitHub }) {
  return kindOf(gh) === "OPEN" ? <OpenPullRequest gh={gh} /> : <OtherPullRequest gh={gh} />;
}

function OpenPullRequest({ gh }: { gh: ReadyGitHub }) {
  const { number } = gh.pr;
  const state = overall(gh.checks);
  const failed = gh.checks.filter((c) => c.state === "failure").length;
  const failing = failed ? `, ${counted(failed, "check")} failed` : "";
  return (
    <StandingButton
      tip={`Pull request #${number}${state ? ` · ${CHECKS[state]}` : ""}`}
      label={`Pull request #${number}, open${failing}`}
      tone="text-ink-2 hover:text-ink"
    >
      {state ? <span className={`size-1.5 rounded-full ${DOT[state]}`} /> : <GitPullRequest width={14} height={14} />}
      <span>#{number}</span>
    </StandingButton>
  );
}

function OtherPullRequest({ gh }: { gh: ReadyGitHub }) {
  const { label, tone } = PR_STATE[kindOf(gh)] ?? PR_STATE.OPEN;
  return (
    <StandingButton
      tip={`Pull request #${gh.pr.number} · ${label}`}
      label={`Pull request #${gh.pr.number}, ${label.toLowerCase()}`}
      tone={`font-medium ${tone}`}
    >
      <GitPullRequest width={14} height={14} />
      <span>{label}</span>
    </StandingButton>
  );
}

function StandingButton({
  tip,
  label,
  tone,
  children,
}: {
  tip: string;
  label: string;
  tone: string;
  children: ReactNode;
}) {
  const open = useStore((s) => s.page === "overview");
  return (
    <Tooltip label={tip}>
      <button
        type="button"
        onClick={() => showPage("overview")}
        aria-pressed={open}
        data-pr
        aria-label={label}
        className={`flex h-6 shrink-0 items-center gap-1.5 rounded-control px-1.5 text-caption tabular-nums hover:bg-hover ${tone}`}
      >
        {children}
      </button>
    </Tooltip>
  );
}

/**
 * A pull request opened by git alone: the host wasn't asked which branch it is against, so the
 * origin's default branch stands in. The dot says so, and the tooltip how to compare otherwise.
 */
function AssumedBase({ number, base }: { number: number; base: string }) {
  const label = `Compared against ${base}, the origin's default branch: nit didn't ask the host which branch #${number} is against. Change it from the file list, or sign in to GitHub.`;
  return <PanelButton number={number} label={label} />;
}

/** A pull request git found that nit can't read: the panel says why, and how to read it. */
function UnreadPullRequest({ number }: { number: number }) {
  const reason = useStore((s) => (s.github?.status === "unavailable" ? s.github.reason : null));
  return <PanelButton number={number} label={`Pull request #${number}${reason ? ` · ${reason}` : ""}`} />;
}

const PanelButton = ({ number, label }: { number: number; label: string }) => (
  <StandingButton tip={label} label={label} tone="text-ink-2 hover:text-ink">
    <span className="size-1.5 rounded-full bg-orange" />
    <span>#{number}</span>
  </StandingButton>
);

/**
 * What this change is, before you read it: who made it and why, then what to read in the order to
 * read it. Beside a pull request's, what is between it and the merge. The loading frame draws it
 * too, from the pull request as you last saw it: only the list is then still to come.
 */
export function Overview() {
  const gh = useStore(readyGitHub);
  const hasFiles = useStore((s) => s.files.length > 0);
  const isLoading = useStore((s) => s.data === null);
  const hasList = hasFiles || isLoading;
  return (
    <section aria-label="Overview" className="@container/page isolate min-w-0 flex-1 bg-page">
      <div className="flex h-full @max-4xl/page:flex-col @max-4xl/page:overflow-y-auto @max-4xl/page:overscroll-y-none">
        {/* With room for both, the description and the list are side by side, each scrolling by itself:
            a pane with nothing to read in it would be half a window left empty. Each is isolated: a pinned header stacked over the pane beside it
            would cut the line between them. */}
        <div
          className={`isolate min-w-0 flex-1 @max-4xl/page:flex-none ${gh?.body.trim() && hasList ? "@container/main" : ""}`}
        >
          <div className="h-full scrolls @5xl/main:flex @5xl/main:overflow-hidden @5xl/main:[scrollbar-gutter:auto] @max-4xl/page:h-auto @max-4xl/page:overflow-visible">
            <div className="@5xl/main:isolate @5xl/main:w-2/5 @5xl/main:shrink-0 @5xl/main:scrolls">
              {gh ? <Byline gh={gh} /> : null}
              <Description gh={gh} />
              {isLoading ? null : <CoReviewLine />}
            </div>
            {hasFiles ? <ReadingList /> : isLoading ? <ReadingListPlace /> : null}
          </div>
        </div>
        {gh ? <BeforeItMerges gh={gh} hasList={hasList} /> : null}
      </div>
    </section>
  );
}

/** The change's title, and what its author says of it; or why there is nothing here. */
function Description({ gh }: { gh: ReadyGitHub | null }) {
  const branch = useStore((s) => s.data?.branch);
  return (
    <div className="px-3 pt-4 pb-6">
      <h1 className="text-display font-semibold text-balance text-ink">{gh?.pr.title ?? branch}</h1>
      <div className="mt-4">
        {gh?.body.trim() ? (
          <section aria-label="Description" className="doc max-w-3xl">
            <Markdown source={gh.body} />
          </section>
        ) : gh ? (
          <p className="text-body text-ink-3">No description.</p>
        ) : (
          <NoPullRequest />
        )}
      </div>
    </div>
  );
}

function NoPullRequest() {
  const web = useStore((s) => s.data?.web ?? null);
  const isUnanswered = useStore(unanswered);
  if (web?.pr) return <Unread web={web} />;
  if (isUnanswered) return <Unanswered>nit couldn't check whether this branch has a pull request.</Unanswered>;
  return (
    <p className="text-body text-ink-3">When this branch has a pull request, its description and checks show here.</p>
  );
}

/**
 * What is between the pull request and its merge. A third of the page while the description has the
 * rest to itself, which is more than it reads well at. With the list beside it (@5xl/main), the list
 * needs that room: the pane is then as wide as the one beside the code, and where it is.
 */
function BeforeItMerges({ gh, hasList }: { gh: ReadyGitHub; hasList: boolean }) {
  const rail = useStore((s) => s.widths.outline);
  return (
    <aside
      aria-label="Before it merges"
      className={`relative flex w-[max(var(--rail),min(36cqw,480px))] max-w-[36vw] shrink-0 flex-col bg-canvas shadow-hairline-l ${hasList ? "@min-[84rem]/page:w-(--rail)" : ""} @max-4xl/page:w-full @max-4xl/page:max-w-none @max-4xl/page:shadow-hairline-t`}
      style={{ "--rail": `${rail}px` } as React.CSSProperties}
    >
      <h2 className="flex h-9 shrink-0 items-center px-3 text-body font-medium text-ink shadow-hairline-b">
        Before it merges
      </h2>
      <div className="min-h-0 flex-1 scrolls @max-4xl/page:overflow-visible">
        <MergeTrack gh={gh} />
      </div>
    </aside>
  );
}

/** How the pull request stands, who opened it and when, and the ways to it. */
function Byline({ gh }: { gh: ReadyGitHub }) {
  const state = PR_STATE[kindOf(gh)];
  return (
    <header className="sticky top-0 z-20 flex h-9 items-center gap-2.5 bg-page pr-1.5 pl-3 text-caption whitespace-nowrap text-ink-3 shadow-hairline-b">
      {state ? (
        <span className={`flex shrink-0 items-center gap-1 font-medium ${state.tone}`}>
          <GitPullRequest width={14} height={14} />
          {state.label}
        </span>
      ) : null}
      <span className="flex min-w-0 items-center gap-1.5">
        {gh.author?.avatar ? <img src={gh.author.avatar} alt="" className="size-4 rounded-full" /> : null}
        {gh.author ? <span className="truncate font-medium text-ink-2">{gh.author.login}</span> : null}
        {gh.openedAt === null ? null : ago(gh.openedAt)}
      </span>
      <span className="flex-1" />
      <span className="flex shrink-0 items-center">
        <CopyNitLink url={gh.pr.url} />
        <Tooltip label="Open on GitHub">
          <a
            href={gh.pr.url}
            target="_blank"
            rel="noreferrer"
            aria-label="Open on GitHub"
            className="flex size-6 items-center justify-center rounded-control text-ink-3 hover:bg-hover hover:text-ink active:scale-97"
          >
            <OpenNewWindow width={14} height={14} />
          </a>
        </Tooltip>
        <IconButton size="sm" label="Docs: the pull request" action="docs" onClick={() => openDocs("pull-request")}>
          <Help />
        </IconButton>
      </span>
    </header>
  );
}

const unanswered = (s: State) => s.github?.status === "unavailable" && !!s.github.unanswered;

/** GitHub didn't answer: what nit couldn't read (`children`), and asking again. */
function Unanswered({ children }: { children: ReactNode }) {
  const reason = useStore((s) => (s.github?.status === "unavailable" ? s.github.reason : ""));
  return (
    <div className="max-w-prose">
      <h2 className="text-body font-medium text-ink">
        <Tooltip label={reason}>
          <span>GitHub didn't answer</span>
        </Tooltip>
      </h2>
      <p className="mt-1 mb-3 text-body text-pretty text-ink-2">{children}</p>
      <TryAgain />
    </div>
  );
}

function TryAgain() {
  const gitHub = useService(IGitHubService);
  // When Try again last asked, and whether nit could: the same answer again reads as a fresh one.
  const [checked, setChecked] = useState<{ at: number; asked: boolean } | null>(null);
  const tryAgain = async () => {
    const asked = await gitHub.checkPullRequest();
    setChecked({ at: Date.now(), asked });
  };
  return (
    <div className="flex items-center gap-3">
      <Button size="sm" onClick={tryAgain}>
        Try again
      </Button>
      {checked ? (
        <output className={`text-caption tabular-nums ${checked.asked ? "text-ink-3" : "text-red"}`}>
          {checked.asked ? "Still no answer" : "Couldn't check. Try again in a moment."} · {clockOf(checked.at)}
        </output>
      ) : null}
    </div>
  );
}

/** A pull request nit found by git alone: what it can't do yet, and the way to it. */
function Unread({ web }: { web: HostWeb }) {
  const isUnanswered = useStore(unanswered);
  const reason = useStore((s) => (s.github?.status === "unavailable" ? s.github.reason : null));
  // A sign-in only where one is missing; where GitHub just didn't answer, asking again is the way on.
  const signedOut = useStore((s) => s.github?.status === "unavailable" && !!s.github.signedOut);
  const link = changeLink(web);
  return (
    <div className="max-w-prose space-y-3">
      {signedOut ? (
        <OneAsk
          title="Sign in to GitHub to see this pull request"
          action={
            <Button tone="primary" size="sm" onClick={() => openPluginSettings("github")}>
              Sign in to GitHub
            </Button>
          }
        >
          {reason}
        </OneAsk>
      ) : isUnanswered ? (
        <Unanswered>{`nit couldn't read #${web.pr}'s description, comments and checks.`}</Unanswered>
      ) : (
        <>
          <p className="text-body text-ink-2">{reason ?? "nit is reaching the pull request…"}</p>
          {web.kind === "github" && reason ? <TryAgain /> : null}
        </>
      )}
      <p className="text-caption text-ink-3">
        {web.kind === "github"
          ? "Until then there's no review to submit here: your comments stay pending. "
          : `nit doesn't post to ${hostName(web)}. `}
        Copy them as Markdown under Comments.
      </p>
      {link ? (
        <a
          href={link}
          target="_blank"
          rel="noreferrer"
          className="inline-flex items-center gap-1.5 text-body text-accent-ink hover:underline"
        >
          Open on {hostName(web)} <OpenNewWindow width={12} height={12} />
        </a>
      ) : null}
    </div>
  );
}

const FLAG = {
  failure: { icon: <XmarkCircle width={14} height={14} />, ink: "text-red", tint: "bg-red-tint" },
  warning: { icon: <WarningTriangle width={14} height={14} />, ink: "text-orange", tint: "bg-orange-tint" },
  notice: { icon: <InfoCircle width={14} height={14} />, ink: "text-ink-3", tint: "bg-inset" },
} as const;

/** What a CI check said about these lines, under them. */
export function CheckAnnotationRow({ id }: { id: string }) {
  const a = useStore((s) => readyGitHub(s)?.annotations.find((x) => x.id === id) ?? null);
  if (!a) return null;
  const l = FLAG[a.level];
  return (
    <MessageSlot>
      <CheckLine check={a.check} title={a.title} message={a.message} mark={<span className={l.ink}>{l.icon}</span>} />
    </MessageSlot>
  );
}

/** What a check said about a line, as one line: its name and first words, and all of it on a click. */
function CheckLine({
  check,
  title,
  message,
  mark,
}: {
  check: string;
  title: string | null;
  message: string;
  mark: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <MessageLine
      mark={mark}
      label={check}
      text={[title, message.trim().split("\n")[0]].filter(Boolean).join(" · ")}
      open={open}
      onToggle={() => setOpen((o) => !o)}
    >
      {title ? <p className="font-medium text-ink">{title}</p> : null}
      <p className="whitespace-pre-wrap">{message}</p>
    </MessageLine>
  );
}

/** Copies nit's link to the pull request (`nit://github.com/acme/shop/pull/7`): it opens the review on whoever's nit opens it. */
function CopyNitLink({ url }: { url: string }) {
  const clipboard = useService(IClipboardService);
  const scheme = appScheme();
  const link = scheme ? nitLink(url, scheme) : null;
  if (!link) return null;
  return (
    <IconButton size="sm" label="Copy nit link" onClick={() => clipboard.copy(link, "nit link")}>
      <Link />
    </IconButton>
  );
}
