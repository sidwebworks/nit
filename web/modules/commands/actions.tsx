import type { DocsPageId } from "@docs/toc";
import { openDocs } from "@docs/toc";
import { detectPlatform } from "@tanstack/react-hotkeys";
import { barOf } from "~/modules/ai/agent-news";
import { IAgentService } from "~/modules/ai/agent-service";
import { IJobService } from "~/modules/ai/job-service";
import { ILicenseService, isAiLockedIn } from "~/modules/ai/license-service";
import { hasDraftToGoTo, isWaiting } from "~/modules/comments/drafts";
import { IDraftsService } from "~/modules/comments/drafts-service";
import { ISuggestionService } from "~/modules/comments/suggestion-service";
import {
  abortMergeOrSay,
  canDeleteFile,
  canMoveConflict,
  canMoveFile,
  canTakeBoth,
  canUndo,
  clear as clearPick,
  markResolved,
  moveConflict,
  moveFile,
  openConflicts,
  take,
  takeFile,
  takeSide,
  undo as undoPick,
  wand,
} from "~/modules/conflicts/session";
import { code, doesSplitFit, openLineMenu } from "~/modules/diff/code-view";
import { hasPixelDiff } from "~/modules/diff/file-facts";
import { revealOpenFile, tree } from "~/modules/files/reveal";
import { IGitHubService } from "~/modules/pull-request/github-service";
import { isPosting } from "~/modules/pull-request/review-post-machine";
import {
  canPostNow,
  IReviewPostService,
  onPullRequest as reviewOnPullRequest,
} from "~/modules/pull-request/review-post-service";
import { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf, IReviewService, revertHere } from "~/modules/review/review-service";
import { hasAdjacentFile, IViewedService } from "~/modules/review/viewed-service";
import { ISecurityService, isScanning } from "~/modules/security/security-service";
import { hasLookupLine, ILookupService } from "~/modules/symbols/lookup-service";
import { IUpdateService, knownOffer } from "~/modules/updates/update-service";
import { scheduleAtNextFrame } from "~/shared/lib/async";
import { reasonOf } from "~/shared/server/answers";
import { conflictsQuery, queryClient } from "~/shared/server/query";
import { LENSES } from "~/shared/server/types";
import type { Action } from "~/shared/services/action-registry";
import { changeLink, hostName } from "~/shared/services/host-links";
import { IKeybindingService } from "~/shared/services/keybinding-service";
import { ILayoutService, isFilesPanelShown } from "~/shared/services/layout-service";
import { INotificationService } from "~/shared/services/notification-service";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { openToSubmit, showPage, showPane, toggleReview, toggleRightPane } from "~/shared/sheets";
import type { ServiceAccessor } from "~/shared/state/service";
import { getState, isAiBusy, setState, threadOf } from "~/shared/state/state";
import {
  ArrowDown,
  ArrowLeft,
  ArrowUp,
  ArrowUpCircle,
  Blame,
  Book,
  Bug,
  ChatLines,
  ChatPlusIn,
  Check,
  CheckCircle,
  CodeBracketsSquare,
  Crosshair,
  DocMagnifyingGlass,
  EditPencil,
  Enlarge,
  Expand,
  GitBranch,
  GitCompare,
  GitMerge,
  GitPullRequest,
  KeyCommand,
  List,
  MagicWand,
  More,
  NavArrowDown,
  NavArrowUp,
  OpenNewWindow,
  Page,
  PixelDiff,
  Refresh,
  Search,
  Send,
  Settings,
  ShieldWarning,
  SidebarCollapse,
  SidebarExpand,
  Sparks,
  Trash,
  Undo,
  ViewColumns2,
  XmarkCircle,
} from "~/ui/icons";

/** The line you picked, back on screen if you scrolled away: what opens under it is seen. */
const showCursor = () => {
  const { cursor } = getState();
  if (cursor) code.reveal?.(cursor);
};
/** A page, as a browser's Space goes: less an eighth, so the lines at the edge stay in sight. */
const PAGE = 0.875;
// Vim's Ctrl+F, B, D and U are free on a Mac; elsewhere the browser's own (find, bookmark, source).
const vimKeys = (k: string) => (detectPlatform() === "mac" ? [k] : []);

/** The code is covered: by the overview or the commits, or by what an AI pass changed. */
const isCodeCovered = () => getState().page !== "files" || (getState().view === "agent" && !getState().browse);

const inConflicts = () => getState().view === "conflicts";

/** The docs' page for where you are: the merge view, search, or the page or pane that is open. */
function docsHere(): DocsPageId | undefined {
  const s = getState();
  if (inConflicts()) return "merge-conflicts";
  if (s.settingsOpen) return "settings";
  if (s.searchOpen) return "search";
  if (s.page === "overview") return "pull-request";
  if (s.beside === "ai") return "ai";
  return undefined;
}
/** A write the conflict view makes; the server's reason, when it refuses, is shown. */
const written = (services: ServiceAccessor, write: Promise<void>) =>
  void write.catch((e) => services.get(INotificationService).error(reasonOf(e)));

const nothingToReview = () => {
  const s = getState();
  return s.data !== null && s.files.length === 0 && !s.browse;
};

/** Whether an action can run right now (the palette lists only these). */
export const available = (a: Action, services: ServiceAccessor) =>
  (!a.when || a.when(services)) &&
  (!nothingToReview() || !!a.alsoIn?.includes("empty")) &&
  (a.needs !== "diff" || (!isCodeCovered() && !getState().browse)) &&
  (a.needs !== "cursor" || !isCodeCovered()) &&
  (!inConflicts() || a.group === "Merge conflicts" || !!a.alsoIn?.includes("merge"));

const focusedDraft = () => getState().drafts.find((d) => d.id === getState().focused);
const onPullRequest = () => reviewOnPullRequest(getState());
/** The comment in focus is answered by your coding agent and waits on you. */
const answeredByAgent = () => focusedDraft()?.replies?.at(-1)?.from === "agent";
/** The comment in focus is your coding agent's, answered or still being worked on. */
const withAgent = () => {
  const d = focusedDraft();
  return !!d && (!!d.replies?.length || getState().desk.working.includes(d.id));
};
const focusedThread = () => threadOf(getState(), getState().focused);

/**
 * An AI action: while AI features are locked (Community) it says so and opens nit Pro in Settings
 * instead. The server decides; this only saves a trip to be told.
 */
function pro(a: Action): Action {
  return {
    ...a,
    get label() {
      return isAiLockedIn(queryClient) ? `${a.label} · nit Pro` : a.label;
    },
    run: (services) => {
      const license = services.get(ILicenseService);
      return license.isAiLocked ? license.openProSettings() : a.run(services);
    },
  };
}

/**
 * The page's own actions, registered with the action registry by app/services.ts. Their ids and keys
 * are written to actions.json by actions.test.ts, for nit's server to check the keys you set
 * (crates/nit-app/src/conf/schema.rs) and for the docs to draw them.
 */
export const actions: Action[] = [
  {
    id: "conflicts",
    alsoIn: ["empty"],
    group: "Merge conflicts",
    label: "Resolve conflicts",
    keys: [],
    icon: <GitMerge />,
    run: () => openConflicts(),
    when: () => !inConflicts() && !!queryClient.getQueryData(conflictsQuery.queryKey)?.operation,
  },
  {
    id: "conflict-next",
    group: "Merge conflicts",
    label: "Next conflict",
    keys: ["n"],
    icon: <NavArrowDown />,
    run: () => moveConflict(1),
    when: () => inConflicts() && canMoveConflict(),
  },
  {
    id: "conflict-prev",
    group: "Merge conflicts",
    label: "Previous conflict",
    keys: ["p"],
    icon: <NavArrowUp />,
    run: () => moveConflict(-1),
    when: () => inConflicts() && canMoveConflict(),
  },
  {
    id: "conflict-next-file",
    group: "Merge conflicts",
    label: "Next file in conflict",
    keys: ["j"],
    icon: <ArrowDown />,
    run: () => moveFile(1),
    when: () => inConflicts() && canMoveFile(),
  },
  {
    id: "conflict-prev-file",
    group: "Merge conflicts",
    label: "Previous file in conflict",
    keys: ["k"],
    icon: <ArrowUp />,
    run: () => moveFile(-1),
    when: () => inConflicts() && canMoveFile(),
  },
  {
    id: "conflict-ours",
    group: "Merge conflicts",
    label: "Take the current side (ours)",
    keys: ["1"],
    icon: <Check />,
    run: (services) => written(services, takeSide("ours")),
    when: inConflicts,
  },
  {
    id: "conflict-theirs",
    group: "Merge conflicts",
    label: "Take the incoming side (theirs)",
    keys: ["2"],
    icon: <Check />,
    run: (services) => written(services, takeSide("theirs")),
    when: inConflicts,
  },
  {
    id: "conflict-both",
    group: "Merge conflicts",
    label: "Take both sides, current then incoming",
    keys: ["3"],
    icon: <Check />,
    run: () => take("ours-theirs"),
    when: () => inConflicts() && canTakeBoth(),
  },
  {
    id: "conflict-both-reversed",
    group: "Merge conflicts",
    label: "Take both sides, incoming then current",
    keys: ["4"],
    icon: <Check />,
    run: () => take("theirs-ours"),
    when: () => inConflicts() && canTakeBoth(),
  },
  {
    id: "conflict-wand",
    group: "Merge conflicts",
    label: "Resolve what the rules can",
    keys: ["w"],
    icon: <MagicWand />,
    run: (services) => {
      const used = wand();
      const counts = [...new Set(used)].map((rule) => `${used.filter((u) => u === rule).length} ${rule}`);
      services
        .get(INotificationService)
        .notify(
          used.length ? `Rules resolved ${used.length}: ${counts.join(", ")}` : "No rule applies to what is left",
        );
    },
    when: inConflicts,
  },
  {
    id: "conflict-clear",
    group: "Merge conflicts",
    label: "Open the conflict again",
    keys: ["x"],
    icon: <Undo />,
    run: () => clearPick(),
    when: inConflicts,
  },
  {
    id: "conflict-edit",
    group: "Merge conflicts",
    label: "Type the result",
    keys: ["e"],
    icon: <EditPencil />,
    run: () => document.querySelector<HTMLTextAreaElement>("[data-conflict-result]")?.focus(),
    when: inConflicts,
  },
  {
    id: "conflict-undo",
    group: "Merge conflicts",
    label: "Undo the last pick",
    keys: ["u"],
    icon: <Undo />,
    run: () => undoPick(),
    when: () => inConflicts() && canUndo(),
  },
  {
    id: "conflict-delete",
    group: "Merge conflicts",
    label: "Delete the file in conflict",
    keys: ["Backspace"],
    icon: <Trash />,
    run: (services) => written(services, takeFile("delete")),
    when: () => inConflicts() && canDeleteFile(),
  },
  {
    id: "conflict-resolve",
    group: "Merge conflicts",
    label: "Mark the file resolved",
    keys: ["Mod+Enter"],
    icon: <CheckCircle />,
    run: (services) => written(services, markResolved()),
    when: inConflicts,
  },
  {
    // The file list has Abort too; a narrow window has no file list, so this is the way there.
    id: "conflict-abort",
    group: "Merge conflicts",
    label: "Abort the merge…",
    keys: [],
    icon: <XmarkCircle />,
    when: () => inConflicts() && queryClient.getQueryData(conflictsQuery.queryKey)?.operation?.kind === "merge",
    // Aborting drops every resolution made so far: it asks first.
    confirm: "Abort the merge? Your picks are dropped.",
    run: (services) => void abortMergeOrSay(services.get(INotificationService)),
  },
  {
    id: "comment",
    needs: "diff",
    group: "Review",
    label: "Comment on selected lines",
    keys: ["c"],
    icon: <ChatPlusIn />,
    // A picture has no lines to comment on: C comments on the file.
    when: () => !!getState().cursor,
    run: (services) => {
      showCursor();
      services.get(IDraftsService).startComment();
    },
  },
  {
    id: "comment-file",
    needs: "diff",
    group: "Review",
    label: "Comment on file",
    keys: ["C"],
    icon: <ChatLines />,
    run: (services) => services.get(IDraftsService).startFileComment(),
  },
  {
    id: "viewed",
    needs: "diff",
    group: "Review",
    get label() {
      const s = getState();
      const file = s.files[s.current];
      return file && s.viewed.has(file.name) ? "Mark file as not viewed" : "Mark file as viewed";
    },
    keys: ["v"],
    icon: <CheckCircle />,
    run: (services) => services.get(IViewedService).toggleCurrentFileViewed(),
  },
  {
    id: "viewed-all",
    group: "Review",
    label: "Mark every shown file as viewed",
    keys: ["V"],
    icon: <CheckCircle />,
    run: (services) => services.get(IViewedService).markShownViewed(),
  },
  {
    id: "viewed-clear",
    group: "Review",
    label: "Clear every viewed mark",
    keys: ["Mod+Shift+v"],
    icon: <Undo />,
    when: () => getState().viewed.size > 0,
    run: (services) => services.get(IViewedService).clearViewed(),
  },
  {
    id: "next-comment",
    group: "Review",
    label: "Next comment",
    keys: ["]"],
    icon: <NavArrowDown />,
    when: () => hasDraftToGoTo(getState()),
    run: (services) => services.get(IDraftsService).focusAdjacentDraft(1),
  },
  {
    id: "prev-comment",
    group: "Review",
    label: "Previous comment",
    keys: ["["],
    icon: <NavArrowUp />,
    when: () => hasDraftToGoTo(getState()),
    run: (services) => services.get(IDraftsService).focusAdjacentDraft(-1),
  },
  {
    id: "next-finding",
    group: "Review",
    label: "Next finding",
    keys: ["Shift+]"],
    icon: <NavArrowDown />,
    when: () => getState().drafts.some(isWaiting),
    run: (services) => services.get(IDraftsService).focusAdjacentFinding(1),
  },
  {
    id: "prev-finding",
    group: "Review",
    label: "Previous finding",
    keys: ["Shift+["],
    icon: <NavArrowUp />,
    when: () => getState().drafts.some(isWaiting),
    run: (services) => services.get(IDraftsService).focusAdjacentFinding(-1),
  },
  {
    id: "edit-comment",
    needs: "diff",
    group: "Review",
    label: "Edit comment",
    keys: ["e"],
    icon: <EditPencil />,
    when: () => !!focusedDraft(),
    run: (services) => {
      const draft = focusedDraft();
      if (draft) services.get(IDraftsService).editDraft(draft.id);
    },
  },
  {
    id: "delete-comment",
    needs: "diff",
    group: "Review",
    label: "Delete comment",
    keys: ["Backspace"],
    icon: <Trash />,
    // A dismissed finding is folded already, and is never posted: there is nothing more to delete.
    when: () => !!focusedDraft() && !focusedDraft()?.proposal?.dismissed,
    run: (services) => {
      const draft = focusedDraft();
      if (draft) services.get(IDraftsService).removeDraft(draft.id);
    },
  },
  {
    id: "apply-suggestion",
    needs: "diff",
    group: "Review",
    label: "Apply suggestion to working tree",
    keys: ["a"],
    icon: <CheckCircle />,
    when: () => focusedDraft()?.suggestion != null,
    run: (services) => {
      const draft = focusedDraft();
      if (draft) void services.get(IDraftsService).applySuggestion(draft.id);
    },
  },
  {
    id: "revert-change",
    needs: "diff",
    group: "Review",
    label: "Revert this change in the working tree",
    keys: ["Mod+Backspace"],
    icon: <Undo />,
    when: () => !focusedDraft() && !!revertHere(getState()),
    run: (services) => void services.get(IReviewService).revertChange(),
  },
  {
    id: "review",
    group: "Review",
    get label() {
      return onPullRequest() ? "Submit review" : "Review all comments";
    },
    keys: ["Mod+Shift+Enter"],
    icon: <ChatLines />,
    run: toggleReview,
  },
  {
    id: "comment-now",
    needs: "diff",
    group: "Review",
    label: "Comment now",
    keys: ["Alt+Mod+Enter"],
    icon: <Send />,
    // One post at a time: while another is on its way, its button waits too.
    when: () => canPostNow(getState()) && !isPosting(getState()) && !!focusedDraft() && !focusedDraft()?.proposal,
    run: (services) => {
      const draft = focusedDraft();
      if (draft) void services.get(IReviewPostService).commentNow(draft.id);
    },
  },
  {
    id: "approve",
    group: "Review",
    label: "Approve…",
    keys: [],
    icon: <CheckCircle />,
    when: onPullRequest,
    run: (services) => {
      services.get(IReviewPostService).setVerdict("APPROVE");
      openToSubmit();
    },
  },
  {
    id: "request-changes",
    group: "Review",
    label: "Request changes…",
    keys: [],
    icon: <XmarkCircle />,
    when: onPullRequest,
    run: (services) => {
      services.get(IReviewPostService).setVerdict("REQUEST_CHANGES");
      openToSubmit();
    },
  },
  pro({
    id: "agent-apply",
    group: "Review",
    label: "Apply comments with AI",
    keys: ["Mod+Shift+a"],
    icon: <Sparks />,
    when: () => getState().agent?.state !== "running" && getState().drafts.some((d) => !d.replyTo),
    run: (services) => void services.get(IAgentService).apply(),
  }),
  {
    id: "security-scan",
    group: "Review",
    label: "Scan for security problems",
    keys: [],
    icon: <ShieldWarning />,
    when: () => !isScanning(getState().security),
    run: (services) => void services.get(ISecurityService).scan(),
  },
  {
    id: "security-findings",
    group: "Review",
    label: "Show security findings",
    keys: [],
    icon: <ShieldWarning />,
    when: () => getState().security !== null,
    run: (services) => services.get(ISecurityService).show(true),
  },
  pro({
    id: "coreview",
    group: "Review",
    label: "Co-review the diff",
    keys: [],
    icon: <Sparks />,
    when: () => !isAiBusy(getState()),
    run: (services) => void services.get(IJobService).coreview(),
  }),
  // The same, with a focus: one palette entry each.
  ...LENSES.filter((l) => l.id !== "general").map((l) =>
    pro({
      id: `coreview-${l.id}`,
      group: "Review",
      label: `Co-review for ${l.label.toLowerCase()}`,
      keys: [],
      icon: <Sparks />,
      when: () => !isAiBusy(getState()),
      run: (services) => void services.get(IJobService).coreview(l.id),
    }),
  ),
  {
    id: "pull-request",
    alsoIn: ["empty"],
    group: "Review",
    label: "Overview",
    keys: ["g p"],
    icon: <GitPullRequest />,
    run: () => showPage("overview"),
  },
  {
    id: "commits",
    alsoIn: ["empty"],
    group: "Review",
    label: "Commits",
    keys: ["g h"],
    icon: <GitBranch />,
    run: () => showPage("commits"),
  },
  {
    id: "comments",
    alsoIn: ["empty"],
    group: "Review",
    label: "Comments",
    keys: ["g m"],
    icon: <ChatLines />,
    run: () => showPane("comments"),
  },
  pro({
    id: "guide",
    group: "Review",
    // With an order already, it is made again: for the files as they are now.
    get label() {
      return getState().data?.guide ? "Make the reading order again" : "Ask AI for a reading order";
    },
    keys: [],
    icon: <Sparks />,
    when: () => !isAiBusy(getState()),
    run: (services) => void services.get(IJobService).guide(),
  }),
  pro({
    id: "learn",
    group: "Review",
    label: "Learn from past reviews",
    keys: [],
    icon: <Sparks />,
    when: () => !isAiBusy(getState()),
    run: (services) => void services.get(IJobService).learn(),
  }),
  pro({
    id: "ask",
    needs: "diff",
    group: "Review",
    label: "Ask about these lines",
    keys: ["Mod+i"],
    icon: <Sparks />,
    when: () => !!getState().cursor && !getState().browse,
    run: (services) => {
      showCursor();
      services.get(IJobService).startAsk();
    },
  }),
  {
    id: "accept-proposal",
    needs: "diff",
    group: "Review",
    label: "Accept the proposed comment",
    keys: ["y"],
    icon: <Check />,
    when: () => {
      const draft = focusedDraft();
      return !!draft && isWaiting(draft);
    },
    run: (services) => {
      const draft = focusedDraft();
      if (draft) services.get(IJobService).accept(draft.id);
    },
  },
  {
    id: "agent-panel",
    alsoIn: ["empty"],
    group: "Review",
    label: "AI panel",
    keys: ["Mod+Shift+i"],
    icon: <Sparks />,
    // Always: a first co-review starts from the panel, before there is anything in it.
    run: () => showPane("ai"),
  },
  {
    id: "suggest",
    needs: "diff",
    group: "Review",
    label: "Suggest a change to these lines",
    keys: ["Mod+Shift+s"],
    icon: <EditPencil />,
    when: () => getState().cursor?.side === "additions",
    run: (services) => {
      showCursor();
      services.get(IDraftsService).startComment();
      const id = getState().editing;
      if (id) void services.get(ISuggestionService).startSuggestion(id);
    },
  },
  {
    id: "search",
    alsoIn: ["empty"],
    group: "Navigate",
    label: "Search the repository",
    keys: ["Mod+Shift+f"],
    icon: <DocMagnifyingGlass />,
    run: (services) => services.get(INavigationService).openSearch(),
  },
  {
    id: "update",
    alsoIn: ["merge", "empty"],
    group: "View",
    get label() {
      return `Update nit to ${knownOffer(queryClient)?.latest ?? ""}`;
    },
    keys: [],
    icon: <ArrowUpCircle />,
    run: (services) => void services.get(IUpdateService).startUpdate(),
    when: () => knownOffer(queryClient) !== null,
  },
  {
    id: "whats-new",
    alsoIn: ["merge", "empty"],
    group: "View",
    label: "What's new in nit",
    keys: [],
    icon: <ArrowUpCircle />,
    run: (services) => services.get(IUpdateService).showNotes(null, null),
  },
  {
    id: "change-base",
    alsoIn: ["empty"],
    group: "Review",
    label: "Change base",
    keys: ["g b"],
    icon: <GitCompare />,
    when: () => getState().data !== null,
    run: () => setState({ palette: "bases" }),
  },
  {
    id: "open-on-host",
    alsoIn: ["empty"],
    group: "View",
    get label() {
      const host = getState().data?.web;
      return `Open this ${host?.pr ? "pull request" : "branch"} on ${host ? hostName(host) : "its host"}`;
    },
    keys: [],
    icon: <OpenNewWindow />,
    // From the origin's address alone: it needs no sign-in to GitHub.
    when: () => {
      const host = getState().data?.web;
      return !!host && !!changeLink(host);
    },
    run: () => {
      const host = getState().data?.web;
      const link = host && changeLink(host);
      if (link) window.open(link, "_blank", "noopener");
    },
  },
  {
    id: "docs",
    alsoIn: ["merge", "empty", "pages"],
    group: "View",
    label: "Docs",
    keys: ["F1"],
    icon: <Book />,
    run: () => openDocs(docsHere()),
  },
  {
    id: "report",
    alsoIn: ["merge", "empty"],
    group: "View",
    label: "Report a problem",
    keys: [],
    icon: <Bug />,
    run: () => setState({ report: { problem: null } }),
  },
  {
    id: "shortcuts",
    alsoIn: ["merge", "empty", "pages"],
    group: "View",
    label: "Keyboard shortcuts",
    keys: ["Mod+/"],
    icon: <KeyCommand />,
    run: (services) => services.get(IKeybindingService).openShortcutsSheet(true),
  },
  {
    id: "settings",
    alsoIn: ["merge", "empty", "pages"],
    group: "View",
    label: "Theme and appearance",
    keys: ["Mod+,"],
    icon: <Settings />,
    run: () => setState((s) => ({ settingsOpen: !s.settingsOpen })),
  },
  {
    id: "reply",
    needs: "diff",
    group: "Review",
    label: "Reply to thread",
    keys: ["r"],
    icon: <ChatLines />,
    when: () => !!focusedThread(),
    run: (services) => {
      const thread = focusedThread();
      if (thread) services.get(IDraftsService).startReply(thread.id);
    },
  },
  {
    id: "resolve",
    needs: "diff",
    group: "Review",
    label: "Resolve or reopen thread",
    keys: ["x"],
    icon: <CheckCircle />,
    when: () => !!focusedThread(),
    run: (services) => {
      const thread = focusedThread();
      if (thread) void services.get(IGitHubService).setThreadResolved(thread.id, !thread.resolved);
    },
  },
  {
    id: "reply-agent",
    group: "Review",
    label: "Reply to your agent",
    keys: ["r"],
    icon: <ChatLines />,
    when: () => answeredByAgent(),
    run: () => setState((s) => ({ answering: s.focused })),
  },
  {
    id: "resolve-agent",
    group: "Review",
    label: "Resolve the comment your agent has",
    keys: ["x"],
    icon: <CheckCircle />,
    when: () => withAgent(),
    run: (services) => {
      const draft = focusedDraft();
      if (draft) services.get(IDraftsService).removeDraft(draft.id, true);
    },
  },
  {
    id: "undo",
    group: "Review",
    label: "Undo",
    keys: ["Mod+z"],
    icon: <Undo />,
    when: (services) => services.get(INotificationService).canUndo,
    run: (services) => services.get(INotificationService).undoLast(),
  },

  {
    id: "next-file",
    group: "Navigate",
    label: "Next file",
    keys: ["j"],
    icon: <ArrowDown />,
    when: () => hasAdjacentFile(getState(), 1),
    run: (services) => services.get(IViewedService).openAdjacentFile(1),
  },
  {
    id: "prev-file",
    group: "Navigate",
    label: "Previous file",
    keys: ["k"],
    icon: <ArrowUp />,
    when: () => hasAdjacentFile(getState(), -1),
    run: (services) => services.get(IViewedService).openAdjacentFile(-1),
  },
  {
    id: "next-unviewed",
    group: "Navigate",
    label: "Next unviewed file",
    keys: ["J"],
    icon: <ArrowDown />,
    run: (services) => services.get(IViewedService).openNextUnviewed(),
  },
  {
    id: "next-changed-since-viewed",
    group: "Navigate",
    label: "Next file changed since you viewed it",
    keys: ["g v"],
    icon: <ArrowDown />,
    when: () => getState().changedSinceViewed.size > 0,
    run: (services) => services.get(IViewedService).openNextChanged(),
  },
  {
    id: "next-change",
    needs: "diff",
    group: "Navigate",
    label: "Next change",
    keys: ["n"],
    icon: <NavArrowDown />,
    run: (services) => services.get(IReviewService).jumpToChange(1),
  },
  {
    id: "prev-change",
    needs: "diff",
    group: "Navigate",
    label: "Previous change",
    keys: ["p"],
    icon: <NavArrowUp />,
    run: (services) => services.get(IReviewService).jumpToChange(-1),
  },
  {
    id: "filter-files",
    alsoIn: ["empty"],
    group: "Navigate",
    label: "Filter the file list",
    keys: ["/"],
    icon: <Page />,
    run: (services) => {
      // At once when the tree is on screen, so the letters typed right after / land in the box.
      if (tree.openSearch && isFilesPanelShown(getState())) return tree.openSearch();
      setState({ searchOpen: false });
      services.get(ILayoutService).showPanel("files", true);
      // The reading-order list has no filter; Go to file covers it there.
      scheduleAtNextFrame(() => (tree.openSearch ? tree.openSearch() : setState({ palette: "files" })));
    },
  },
  {
    id: "files",
    alsoIn: ["empty"],
    group: "Navigate",
    label: "Go to file",
    keys: ["Mod+p"],
    icon: <Page />,
    run: () => setState({ palette: "files" }),
  },
  {
    id: "line-down",
    needs: "cursor",
    group: "Navigate",
    label: "Next line",
    keys: ["ArrowDown"],
    icon: null,
    hidden: true,
    run: (services) => services.get(IReviewService).moveCursor(1),
  },
  {
    id: "line-up",
    needs: "cursor",
    group: "Navigate",
    label: "Previous line",
    keys: ["ArrowUp"],
    icon: null,
    hidden: true,
    run: (services) => services.get(IReviewService).moveCursor(-1),
  },
  {
    id: "page-down",
    needs: "cursor",
    group: "Navigate",
    label: "Scroll down a page",
    keys: ["Space", "PageDown", ...vimKeys("Control+f")],
    icon: <ArrowDown />,
    run: () => code.page?.(PAGE),
  },
  {
    id: "page-up",
    needs: "cursor",
    group: "Navigate",
    label: "Scroll up a page",
    keys: ["Shift+Space", "PageUp", ...vimKeys("Control+b")],
    icon: <ArrowUp />,
    run: () => code.page?.(-PAGE),
  },
  {
    id: "half-page-down",
    needs: "cursor",
    group: "Navigate",
    label: "Scroll down half a page",
    keys: vimKeys("Control+d"),
    icon: <ArrowDown />,
    run: () => code.page?.(0.5),
  },
  {
    id: "half-page-up",
    needs: "cursor",
    group: "Navigate",
    label: "Scroll up half a page",
    keys: vimKeys("Control+u"),
    icon: <ArrowUp />,
    run: () => code.page?.(-0.5),
  },
  {
    id: "extend-down",
    needs: "diff",
    group: "Navigate",
    label: "Extend selection down",
    keys: ["Shift+ArrowDown"],
    icon: null,
    hidden: true,
    run: (services) => services.get(IReviewService).moveCursor(1, true),
  },
  {
    id: "extend-up",
    needs: "diff",
    group: "Navigate",
    label: "Extend selection up",
    keys: ["Shift+ArrowUp"],
    icon: null,
    hidden: true,
    run: (services) => services.get(IReviewService).moveCursor(-1, true),
  },

  {
    id: "full-file",
    needs: "diff",
    group: "View",
    label: "Show whole file / fold unchanged",
    keys: ["f"],
    icon: <Expand />,
    run: (services) => {
      const f = currentFileOf(getState());
      if (f) void services.get(IReviewService).showWholeFile(f.name, !getState().fullFiles.has(f.name));
    },
  },
  {
    id: "style",
    group: "View",
    label: "Toggle split / unified",
    keys: ["s"],
    icon: <ViewColumns2 />,
    // Too narrow for two columns, the diff is unified whatever the choice.
    when: doesSplitFit,
    run: (services) => services.get(ILayoutService).toggleDiffStyle(),
  },
  {
    id: "blame",
    needs: "diff",
    group: "View",
    label: "Toggle inline blame",
    keys: [],
    icon: <Blame />,
    run: (services) => services.get(IPreferencesService).updatePreferences({ blame: !getState().prefs.blame }),
  },
  {
    id: "imageDiff",
    needs: "diff",
    group: "View",
    label: "Toggle pixel diff",
    keys: ["d"],
    icon: <PixelDiff />,
    when: () => hasPixelDiff(currentFileOf(getState())),
    run: (services) => services.get(ILayoutService).showImageDiff(),
  },
  {
    id: "sidebar",
    alsoIn: ["empty"],
    group: "View",
    label: "Toggle the left pane",
    keys: ["Mod+\\"],
    icon: <SidebarCollapse />,
    run: (services) => services.get(ILayoutService).showPanel("files"),
  },
  {
    id: "agent-news",
    group: "Review",
    label: "Show what your agent changed",
    keys: ["r"],
    icon: <Page />,
    when: () => barOf(getState()) === "changed",
    run: (services) => services.get(IAgentService).showAnswers(),
  },
  // After the code moved underneath the review, this brings it up to the code (refreshCode).
  {
    id: "reload",
    alsoIn: ["empty"],
    group: "View",
    label: "Reload changes",
    keys: ["r"],
    icon: <Refresh />,
    run: (services) =>
      void (getState().agentNews?.state === "waiting"
        ? services.get(IAgentService).bringIn()
        : services.get(IReviewService).refreshFromCode()),
  },
  {
    id: "outline",
    alsoIn: ["empty"],
    group: "View",
    label: "Toggle the right pane",
    keys: ["O"],
    icon: <SidebarExpand />,
    run: toggleRightPane,
  },
  {
    id: "focus",
    group: "View",
    label: "Toggle focus mode",
    keys: ["z"],
    icon: <Enlarge />,
    // The merge view is its own page, with no review to read.
    when: () => getState().view !== "conflicts",
    run: (services) => services.get(ILayoutService).setFocusMode(),
  },

  {
    id: "reveal",
    needs: "diff",
    group: "Navigate",
    label: "Reveal the open file in the file list",
    keys: ["g f"],
    icon: <Crosshair />,
    run: (services) => revealOpenFile(services),
  },
  {
    id: "coreview-summary",
    group: "Navigate",
    label: "Go to the co-review",
    keys: ["g a"],
    icon: <Sparks />,
    when: () => !!getState().data?.coreview,
    run: (services) => services.get(IJobService).openCoReview(),
  },
  {
    id: "definition",
    needs: "cursor",
    group: "Navigate",
    label: "Go to definition",
    keys: ["g d"],
    icon: <CodeBracketsSquare />,
    when: () => hasLookupLine(getState()),
    run: (services) => void services.get(ILookupService).lookUp("definition"),
  },
  {
    id: "references",
    needs: "cursor",
    group: "Navigate",
    label: "Find references",
    keys: ["g r"],
    icon: <Search />,
    when: () => hasLookupLine(getState()),
    run: (services) => void services.get(ILookupService).lookUp("references"),
  },
  // Asked of the file's language server; without one the peek says so.
  {
    id: "type-definition",
    needs: "cursor",
    group: "Navigate",
    label: "Go to type definition",
    keys: ["g t"],
    icon: <CodeBracketsSquare />,
    when: () => hasLookupLine(getState()),
    run: (services) => void services.get(ILookupService).lookUp("type"),
  },
  {
    id: "implementations",
    needs: "cursor",
    group: "Navigate",
    label: "Find implementations",
    keys: ["g i"],
    icon: <Search />,
    when: () => hasLookupLine(getState()),
    run: (services) => void services.get(ILookupService).lookUp("implementations"),
  },
  {
    id: "callers",
    needs: "cursor",
    group: "Navigate",
    label: "Find callers",
    keys: ["g c"],
    icon: <Search />,
    when: () => hasLookupLine(getState()),
    run: (services) => void services.get(ILookupService).lookUp("callers"),
  },
  {
    id: "symbols",
    needs: "cursor",
    group: "Navigate",
    label: "Go to symbol in file",
    keys: ["@"],
    icon: <List />,
    run: () => setState({ palette: "symbols" }),
  },
  {
    id: "back",
    group: "Navigate",
    label: "Go back",
    keys: ["Mod+["],
    icon: <ArrowLeft />,
    when: (services) => services.get(INavigationService).canGoBack,
    whenOff: "Nothing to go back to",
    run: (services) => services.get(INavigationService).goBack(),
  },
  {
    id: "open-in-editor",
    needs: "cursor",
    group: "Navigate",
    label: "Open in editor",
    keys: ["o"],
    icon: <OpenNewWindow />,
    run: (services) => void services.get(INavigationService).openInEditor(),
  },
  // The right-click menu without the mouse; Shift+F10 is the system's own key for it.
  {
    id: "line-menu",
    needs: "cursor",
    group: "Navigate",
    label: "Show the line's actions",
    keys: ["Shift+F10"],
    icon: <More />,
    when: () => hasLookupLine(getState()),
    whenOff: "No line here to show actions for",
    run: () => openLineMenu(),
  },
];
