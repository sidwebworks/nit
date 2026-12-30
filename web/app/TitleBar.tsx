import { Popover } from "@base-ui/react/popover";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { type ComponentProps, type MouseEvent, useEffect, useState } from "react";
import icon from "~/assets/icon.svg";
import { PullRequestButton } from "~/modules/pull-request/ui/PullRequest";
import {
  Decision,
  MyReviewLine,
  ReviewSubmit,
  ShowPending,
  usePendingCount,
  useTroubles,
} from "~/modules/pull-request/ui/ReviewSubmit";
import { baseName, otherThanPullRequest, UNCOMMITTED } from "~/modules/review/base";
import { INavigationService } from "~/modules/review/navigation-service";
import { SettingsButton } from "~/modules/settings/ui/SettingsEntry";
import { pageReview } from "~/shared/server/api";
import { commitsQuery, waitingQuery } from "~/shared/server/query";
import { ownerAvatar } from "~/shared/services/host-links";
import { ILayoutService, isFilesPanelShown } from "~/shared/services/layout-service";
import { isRightPaneShown, openToSubmit, placeToSubmit, showPage, toggleRightPane } from "~/shared/sheets";
import { useLastSeen } from "~/shared/state/last-seen";
import { useService } from "~/shared/state/service";
import { type Page, readyGitHub, setState, useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { Code, GitCommit, Page as PageIcon, Search, Send, SidebarCollapse } from "~/ui/icons";
import { POPUP } from "~/ui/Menu";
import { Skeleton } from "~/ui/marks";
import { Tabs } from "~/ui/Tabs";
import { Kbd, Tooltip } from "~/ui/Tooltip";

/**
 * The window's top: whose code this is, the pages of the review, and the one thing a review ends
 * with. It is the same on every page, so nothing in it moves as you go between them. What comes
 * before the tabs is as wide as the pane below it, so the first tab starts where the page does.
 * The first time a review is opened, what depends on its answer (how many files, whether there is
 * something to submit) isn't drawn before it: it would be drawn in one place and then in another.
 */
export function TitleBar() {
  const lastSeen = useLastSeen();
  const hasNoData = useStore((s) => s.data === null);
  // One that didn't open has its name here and nothing to go to: its pages, search and Submit wait.
  const didntOpen = useStore((s) => s.data === null && s.error !== null);
  const unknown = hasNoData && (!lastSeen || didntOpen) ? "invisible" : "";
  const beside = useStore((s) => (isFilesPanelShown(s) && !s.narrow ? s.widths.files : null));
  return (
    <header className="@container/title relative z-20 flex h-9 shrink-0 items-center gap-2 bg-canvas pr-2 shadow-hairline-b">
      <div
        className="flex h-full min-w-0 shrink-0 items-center gap-2 pr-1.5 pl-2 @max-3xl/title:shrink"
        style={beside ? { width: beside, maxWidth: "36vw" } : { maxWidth: "50vw" }}
      >
        <HomeLink />
        <Compared />
        <PullRequestButton />
      </div>
      <span className={`-ml-2 flex shrink-0 ${unknown}`}>
        <Pages />
      </span>
      <span className="flex-1" />
      <button
        type="button"
        onClick={() => setState({ palette: "all" })}
        className={`flex h-7 w-52 shrink-0 items-center gap-1.5 rounded-control bg-field pr-1 pl-2 text-body text-ink-3 hover:bg-hover hover:text-ink-2 @max-5xl/title:hidden ${unknown}`}
      >
        <Search width={14} height={14} />
        <span className="flex-1 truncate text-left">Go to…</span>
        <Kbd k="Mod+k" quiet />
      </button>
      <span className={`flex shrink-0 items-center ${unknown}`}>
        <PaneButtons />
        <SettingsButton />
      </span>
      {didntOpen ? null : <SubmitReview />}
    </header>
  );
}

/** The branch, and what it is compared with. */
function Compared() {
  const lastSeen = useLastSeen();
  const branch = useStore((s) => s.data?.branch ?? lastSeen?.branch);
  const base = useStore((s) => s.data?.base ?? lastSeen?.base);
  // On the base itself there is one name to say, and it is the one to press for another base.
  const isOnBase = !!branch && branch === baseName(base ?? "");
  return (
    <div className="flex min-w-0 flex-1 items-baseline gap-1.5">
      {isOnBase ? null : branch ? (
        <span className="min-w-0 truncate text-body font-medium text-ink" title={branch}>
          {branch}
        </span>
      ) : (
        <Skeleton className="coming w-28" />
      )}
      <span className={isOnBase ? "contents" : "contents @max-4xl/title:hidden"}>
        <BaseButton alone={isOnBase} />
      </span>
    </div>
  );
}

/** The review's pages, each with how much is on it. */
function Pages() {
  const lastSeen = useLastSeen();
  const navigation = useService(INavigationService);
  const loading = useStore((s) => s.data === null);
  const count = useStore((s) => (s.data ? s.files.length : lastSeen?.files));
  const page = useStore((s) => s.page);
  const rev = useStore((s) => s.rev);
  const read = useQuery({ ...commitsQuery(rev), enabled: !loading, placeholderData: keepPreviousData }).data;
  // Until they are read, as many as you last saw, so the count doesn't pop in.
  const commits = read ? (read.own ? read.commits.length : undefined) : (lastSeen?.commits ?? undefined);
  const go = (to: Page) => {
    showPage(to);
    if (to === "files") navigation.closeSearch();
  };
  return (
    <Tabs
      label="Pages of the review"
      value={page}
      onChange={go}
      options={[
        { value: "overview", label: "Overview", icon: <PageIcon /> },
        { value: "files", label: "Files", icon: <Code />, ...(count !== undefined ? { total: count } : {}) },
        {
          value: "commits",
          label: "Commits",
          icon: <GitCommit />,
          ...(commits !== undefined ? { total: commits } : {}),
        },
      ]}
    />
  );
}

/** Shows or hides the panes beside the page; before them the search, in a window too narrow for its field. */
function PaneButtons() {
  const layout = useService(ILayoutService);
  const left = useStore(isFilesPanelShown);
  const right = useStore(isRightPaneShown);
  return (
    <>
      {/* The search field's place in a window too narrow for it. */}
      <span className="contents @5xl/title:hidden">
        <IconButton label="Search files and commands" keys="Mod+k" onClick={() => setState({ palette: "all" })}>
          <Search />
        </IconButton>
      </span>
      <IconButton
        label={left ? "Hide the left pane" : "Show the left pane"}
        action="sidebar"
        aria-pressed={left}
        onClick={() => layout.showPanel("files")}
      >
        <SidebarCollapse weight={left ? "fill" : "regular"} />
      </IconButton>
      <IconButton
        label={right ? "Hide the right pane" : "Show the right pane"}
        action="outline"
        aria-pressed={right}
        onClick={toggleRightPane}
      >
        <SidebarCollapse weight={right ? "fill" : "regular"} className="-scale-x-100" />
      </IconButton>
    </>
  );
}

/** The button itself: what it does, and how many comments go with it. */
function Face({
  pending,
  onClick,
  ...props
}: { pending: number; onClick?: ((event: MouseEvent<HTMLButtonElement>) => unknown) | undefined } & Omit<
  ComponentProps<typeof Button>,
  "children" | "tone" | "size" | "onClick"
>) {
  return (
    <Button {...props} {...(onClick ? { onClick } : {})} tone="primary" size="sm">
      <Send width={14} height={14} className="hidden @max-2xl/title:block" />
      <span className="@max-2xl/title:sr-only">Submit review</span>
      {pending ? (
        <span className="-mr-1 flex h-4 min-w-4 items-center justify-center rounded-chip bg-current/20 px-1 text-micro tabular-nums">
          {pending}
        </span>
      ) : null}
    </Button>
  );
}

/** Ends a review: the summary, the verdict and Submit, in a box that hangs from its button and covers no page. */
export function SubmitReview() {
  const lastSeen = useLastSeen();
  const gh = useStore(readyGitHub);
  const pending = usePendingCount();
  const isAwaited = useStore((s) => (s.data ? !s.github && !!s.data.web?.pr : !lastSeen));
  // Asked for before GitHub answered, which then said there is no review to submit there.
  const isRefused = useStore((s) => s.submitOpen && placeToSubmit(s) !== "box");
  useEffect(() => {
    if (!isRefused) return;
    setState({ submitOpen: false });
    openToSubmit();
  }, [isRefused]);
  // Its pull request is on the way: the place is kept, so the tools beside it don't move for it.
  // Nor is it drawn before the review it ends, the first time that is opened.
  if (!gh || isAwaited) return isAwaited ? <Face pending={pending} className="invisible" disabled /> : null;
  return <SubmitBox gh={gh} pending={pending} />;
}

/** Its button is green whatever the pull request's state; what is wrong with that, its tooltip and the box say. */
function SubmitBox({ gh, pending }: { gh: Parameters<typeof useTroubles>[0]; pending: number }) {
  const open = useStore((s) => s.submitOpen);
  const found = useTroubles(gh);
  return (
    <Popover.Root open={open} onOpenChange={(submitOpen) => setState({ submitOpen })}>
      <Tooltip label={found.length ? found.join(" · ") : "Your summary, verdict and pending comments"} action="review">
        <Popover.Trigger render={(props) => <Face {...props} pending={pending} />} />
      </Tooltip>
      <Popover.Portal>
        <Popover.Positioner side="bottom" align="end" sideOffset={6} collisionPadding={8} className="z-50">
          <Popover.Popup className={`${POPUP} w-[min(380px,calc(100vw-16px))] p-3`}>
            <div className="mb-2 flex h-6 items-center justify-between gap-2">
              <Popover.Title className="text-body font-medium text-ink">Submit review</Popover.Title>
              <Decision gh={gh} />
            </div>
            {gh.myReview ? (
              <div className="mb-2">
                <MyReviewLine gh={gh} />
              </div>
            ) : null}
            <ReviewSubmit gh={gh} pending={<ShowPending />} />
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

/**
 * What the review is compared with, at the head of the file list: press it for another. On a base
 * that isn't its pull request's, it says so. `alone`: the branch is its own base, named once.
 */
export function BaseButton({ alone = false }: { alone?: boolean }) {
  const lastSeen = useLastSeen();
  const base = useStore((s) => s.data?.base ?? lastSeen?.base);
  const own = useStore(otherThanPullRequest);
  if (!base) return null;
  const uncommitted = base === UNCOMMITTED;
  const name = uncommitted ? "uncommitted" : baseName(base);
  const label = own
    ? `Compared with ${name}, not the pull request's ${baseName(own)}. Change base`
    : uncommitted
      ? "What isn't committed yet. Change base"
      : `Compared with ${base}. Change base`;
  return (
    <>
      {uncommitted || alone ? null : <span className="shrink-0 text-caption text-ink-3">into</span>}
      <Tooltip label={label} action="change-base">
        <button
          type="button"
          aria-label={label}
          aria-haspopup="dialog"
          onClick={() => setState({ palette: "bases" })}
          className={`-mx-1 flex h-5 min-w-0 items-center rounded-chip px-1 hover:bg-hover hover:text-ink active:scale-97 ${
            own ? "text-orange-ink" : alone ? "text-ink" : "text-ink-2"
          } ${alone ? "text-body font-medium" : "text-caption"}`}
        >
          <span
            className={`truncate underline decoration-line-strong decoration-dotted underline-offset-3 ${uncommitted || alone ? "" : "font-mono"}`}
          >
            {name}
          </span>
        </button>
      </Tooltip>
    </>
  );
}

/**
 * nit's logo, at the head of the page: the way back to every review. In a pull request's review it
 * shows the picture of the organisation (or person) it belongs to, so a window says whose code it
 * is; nit's own icon shows where there is none. Until it is known which of the two it is, and the
 * picture is in, their place is grey: one never replaces the other. It counts the pull
 * requests that wait for you there (asking for your review, or changed since it), so one that
 * arrives while you are in a review is seen from it. The one this review is for isn't counted.
 */
export function HomeLink() {
  // Compared with another base, this page is another review of the same pull request.
  const url = useStore((s) => readyGitHub(s)?.pr.url ?? null);
  const waiting = useQuery(waitingQuery).data;
  const elsewhere = [...(waiting?.pullRequests ?? []), ...(waiting?.changed ?? [])].filter(
    (pr) => pr.review !== pageReview && pr.url !== url,
  );
  const count = elsewhere.length;
  const label = count ? `All reviews · ${count} waiting for you` : "All reviews";
  const isAwaited = useStore((s) => !s.github && (!s.data || !!s.data.web?.pr));
  const avatar = ownerAvatar(url);
  // The one you last saw here is in the browser's cache.
  const [loaded, setLoaded] = useState(() => (isAwaited ? null : avatar));
  const [failed, setFailed] = useState<string | null>(null);
  const isOwned = avatar !== null && avatar !== failed;
  return (
    <Tooltip label={label}>
      <a
        href="/"
        aria-label={label}
        className="relative flex size-7 shrink-0 items-center justify-center rounded-control hover:bg-hover active:scale-97"
      >
        {isOwned ? (
          <img
            key={avatar}
            src={avatar}
            alt=""
            width={20}
            height={20}
            decoding="sync"
            data-owner=""
            onLoad={() => setLoaded(avatar)}
            onError={() => setFailed(avatar)}
            className={`size-5 rounded-chip ring-1 ring-line ${loaded === avatar ? "" : "bg-selected"}`}
          />
        ) : isAwaited ? (
          <span className="size-5 rounded-chip bg-selected" />
        ) : (
          <img src={icon} alt="" width={20} height={20} decoding="sync" className="size-5" />
        )}
        {count ? (
          <span className="absolute -top-0.5 -right-0.5 flex h-3.5 min-w-3.5 items-center justify-center rounded-chip bg-accent-solid px-0.5 font-mono text-micro font-medium text-on-accent">
            {count}
          </span>
        ) : null}
      </a>
    </Tooltip>
  );
}
