import { CatchBoundary, lazyRouteComponent } from "@tanstack/react-router";
import { Suspense, useEffect, useState } from "react";
import { SignInDialog } from "~/modules/ai/ui/SignIn";
import { Shortcuts } from "~/modules/commands/ui/keyboard";
import { Palette } from "~/modules/commands/ui/Palette";
import { ShortcutsSheet } from "~/modules/commands/ui/ShortcutsSheet";
import { Commits } from "~/modules/commits/ui/Commits";
import { DiffPane } from "~/modules/diff/ui/DiffPane";
import { CodeProviders } from "~/modules/diff/ui/pool";
import { StartList } from "~/modules/launchpad/ui/StartList";
import { IGitHubService } from "~/modules/pull-request/github-service";
import { Overview } from "~/modules/pull-request/ui/PullRequest";
import { ErrorScreen } from "~/modules/report/ui/ErrorScreen";
import { tabTitle } from "~/modules/review/base";
import { ILiveService } from "~/modules/review/live-service";
import { currentFileOf, IReviewService } from "~/modules/review/review-service";
import { ChangesPane } from "~/modules/review/ui/ChangesPane";
import { FilePane } from "~/modules/review/ui/FilePane";
import { FocusRail } from "~/modules/review/ui/Focus";
import { StaleToast } from "~/modules/review/ui/StaleToast";
import { useFindMarks } from "~/modules/search/marks";
import { loadSettings, SettingsDialog } from "~/modules/settings/ui/SettingsEntry";
import { HoverCard } from "~/modules/symbols/ui/HoverCard";
import { IUpdateService } from "~/modules/updates/update-service";
import { disposableInterval, runWhenIdle } from "~/shared/lib/async";
import { onceShown } from "~/shared/lib/event";
import { MutableDisposable } from "~/shared/lib/lifecycle";
import { basename } from "~/shared/lib/words";
import { pageReview } from "~/shared/server/api";
import { allFilesQuery, askForSettings, queryClient, warmCommits } from "~/shared/server/query";
import { IConnectionService } from "~/shared/services/connection-service";
import { isFilesPanelShown } from "~/shared/services/layout-service";
import { isRightPaneShown } from "~/shared/sheets";
import { openedWith, useLastSeen } from "~/shared/state/last-seen";
import { useService } from "~/shared/state/service";
import { getState, readyGitHub, useStore } from "~/shared/state/state";
import { AllReviews, Reload } from "~/ui/EmptyState";
import { Loader } from "~/ui/Loader";
import { LoadingFrame } from "./LoadingFrame";
import { AllFiles, LeftPane, Overlay, RightPane } from "./SidePanes";
import { StatusBar } from "./StatusBar";
import { TitleBar } from "./TitleBar";

/** How often the pull request is asked about while the tab is visible. */
const GITHUB_POLL_MS = 60_000;

/** What stands in for the code when drawing it broke. */
function BrokenPane({ error }: { error: unknown }) {
  const name = useStore((s) => currentFileOf(s)?.name);
  return (
    <div className="min-w-0 flex-1">
      <ErrorScreen
        error={error}
        title={name ? `nit couldn't show ${basename(name)}` : "nit couldn't show this"}
        body="The rest of the review still works."
        actions={<Reload />}
      />
    </div>
  );
}

// Shown only while a merge has conflicts, so its code loads when it first opens, not with every review.
const ConflictsPane = lazyRouteComponent(() => import("~/modules/conflicts/ui/ConflictsPane"), "ConflictsPane");

/** A review in one window: a title bar, the files, the page you are on, what goes with it, a status bar. */
export function App() {
  return (
    <CodeProviders>
      <Review />
      <Opening />
      {/* Beside the review, not in it: opened by the address, it is there before the review is, and stays as that comes in. */}
      <SettingsDialog />
    </CodeProviders>
  );
}

/**
 * A review opened for the first time: nit's mark and what is being done, until its window is drawn
 * behind them. One you were in already comes back as its own window (LoadingFrame).
 */
function Opening() {
  const lastSeen = useLastSeen();
  const [isGone, setGone] = useState(lastSeen !== null);
  const steps = useStore((s) => s.loading);
  const isDone = useStore((s) => s.data !== null || s.error !== null);
  return isGone ? null : (
    <Loader steps={steps} since={openedWith.length ? null : 0} isDone={isDone} onGone={() => setGone(true)} />
  );
}

/** What a review keeps up while it is open: live changes, its pull request, and coming back to it. */
function useUpToDate() {
  const review = useService(IReviewService);
  const live = useService(ILiveService);
  const gitHub = useService(IGitHubService);
  const updates = useService(IUpdateService);
  const nitConnection = useService(IConnectionService);
  useEffect(() => {
    const connection = new MutableDisposable();
    const shown = onceShown(() => {
      // An update under way, or one just done: the server's to say, on every load.
      void updates.loadStatus();
      connection.value = live.connect();
    });
    // Threads refresh every minute while the tab is visible (and when you come back to it).
    const poll = disposableInterval(
      () => document.visibilityState === "visible" && void gitHub.loadPullRequest(),
      GITHUB_POLL_MS,
    );
    // Coming back to the tab, or nit to the page, picks up edits made in the editor or by an agent.
    const reload = () => {
      // Not while a suggestion is typed into the diff: a reload would swap the file under the editor.
      if (getState().editing === null && !getState().suggesting) void review.loadReview({ quiet: true });
    };
    const onVisible = () => {
      if (document.visibilityState !== "visible") return;
      reload();
      void gitHub.loadPullRequest();
    };
    document.addEventListener("visibilitychange", onVisible);
    const returned = nitConnection.onDidReturn(onVisible);
    const missed = live.onDidMissChange(reload);
    return () => {
      poll.dispose();
      returned.dispose();
      missed.dispose();
      document.removeEventListener("visibilitychange", onVisible);
      shown.dispose();
      connection.dispose();
    };
  }, [review.loadReview, gitHub.loadPullRequest, live, nitConnection, updates]);
}

/**
 * What a click away from the code needs, asked for once the page has nothing better to do: every
 * file's list, the newest commit's changes (when small), a merge's conflicts and Settings then open
 * drawn, not empty for a moment.
 */
function useWithinReach() {
  const rev = useStore((s) => s.rev);
  useEffect(() => {
    if (!rev) return;
    const idle = runWhenIdle(() => {
      void Promise.allSettled([
        AllFiles.preload?.(),
        ConflictsPane.preload?.(),
        queryClient.query(allFilesQuery(rev)),
        warmCommits(queryClient, rev),
        loadSettings(),
        askForSettings(pageReview),
      ]);
    });
    return () => idle.dispose();
  }, [rev]);
}

function useTabTitle() {
  const title = useStore((s) => tabTitle(s.data, readyGitHub(s)?.pr ?? null));
  useEffect(() => {
    document.title = title;
  }, [title]);
}

/** The review, once it is in; before that its frame, or why it didn't open. */
function Review() {
  const hasData = useStore((s) => s.data !== null);
  const error = useStore((s) => s.error);
  const isConflicts = useStore((s) => s.view === "conflicts");
  const lastSeen = useLastSeen();
  useFindMarks();
  useTabTitle();
  useUpToDate();
  useWithinReach();
  // In the window as it is drawn, under its title bar: what went wrong, and the way back.
  if (error && !hasData)
    return (
      <div className="flex h-full flex-col">
        <TitleBar />
        <div className="flex min-h-0 flex-1 bg-page">
          <ErrorScreen
            error={error.cause}
            title="This review didn't open"
            actions={
              <>
                <AllReviews tone="primary" />
                <Reload tone="secondary" />
              </>
            }
          />
        </div>
      </div>
    );
  if (!hasData) return lastSeen ? <LoadingFrame /> : null;
  // A merge stopped on conflicts takes the whole page: its own file list, no outline.
  if (isConflicts)
    return (
      <div className="flex h-full">
        <Suspense fallback={null}>
          <ConflictsPane />
        </Suspense>
        <Shortcuts />
        <Palette />
        <ShortcutsSheet />
      </div>
    );
  return <ReviewWindow />;
}

function ReviewWindow() {
  const narrow = useStore((s) => s.narrow);
  const files = useStore(isFilesPanelShown);
  const right = useStore(isRightPaneShown);
  const focus = useStore((s) => s.focusMode);
  // What the pane draws: another file, or the same one read again, is tried afresh.
  const pane = useStore((s) => `${s.rev}:${currentFileOf(s)?.name}:${s.view}:${s.browse?.path}:${s.page}`);
  return (
    <div className="flex h-full flex-col">
      {/* Under a side pane's overlay nothing takes the focus or a click: the pane has them. */}
      <div inert={narrow && (files || right)} className="flex min-h-0 flex-1 flex-col">
        {focus ? null : <TitleBar />}
        <StaleToast />
        <div className="flex min-h-0 flex-1">
          {focus ? <FocusRail /> : null}
          {files && !narrow ? <LeftPane /> : null}
          {/* A file that can't be drawn leaves the rest of the review: another file, your comments. */}
          <CatchBoundary getResetKey={() => pane} errorComponent={BrokenPane}>
            <MiddlePane />
          </CatchBoundary>
          {right && !narrow ? <RightPane /> : null}
        </div>
        {focus ? null : <StatusBar />}
      </div>
      {files && narrow ? (
        <Overlay side="left">
          <LeftPane />
        </Overlay>
      ) : null}
      {right && narrow ? (
        <Overlay side="right">
          <RightPane />
        </Overlay>
      ) : null}
      <Shortcuts />
      <Palette />
      <HoverCard />
      <SignInDialog />
      <ShortcutsSheet />
    </div>
  );
}

/** The page you are on: the overview, the commits, or the file you are reading. */
function MiddlePane() {
  const page = useStore((s) => s.page);
  const browsing = useStore((s) => s.browse !== null);
  const isEmpty = useStore((s) => !s.files.length);
  const view = useStore((s) => s.view);
  if (page === "overview") return <Overview />;
  if (page === "commits") return <Commits />;
  if (browsing) return <FilePane />;
  if (isEmpty) return <StartList />;
  return view === "agent" ? <ChangesPane /> : <DiffPane />;
}
