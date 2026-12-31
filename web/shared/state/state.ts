import type { FileDiffMetadata } from "@pierre/diffs";
import type { AgentNews, AnswerAt } from "~/modules/ai/agent-news";
import type { Problem } from "~/modules/report/report";
import type { LoadStep } from "../lib/work";
import type { PluginRun, SecurityScan } from "../server/answers";
import type { GitHubState, ReviewEvent } from "../server/github";
import type { Place } from "../server/nit";
import type { Desk, Stale } from "../server/types";
import type { AgentRun, AskThread, Draft, FileCategory, Job, LiveEvent, Prefs, ReviewData, Side } from "../server/wire";
import { initialLayout } from "../services/layout-service";
import { initialPreferences } from "../services/preferences-service";
import { addressNow, isCodeInAddress, placeOfPanel } from "./address";
import { openedWith } from "./last-seen";
import { type StatePatch, Store, useStoreSelector } from "./service";

export type Point = { side: Side; line: number };
/** A tab of the right pane that stands beside the code in place of the outline. */
export type Beside = "comments" | "ai" | "people";
/** What the middle of the window shows. */
export type Page = "overview" | "files" | "commits";

const SETTINGS_PAGES = [
  "appearance",
  "diff",
  "notifications",
  "bindings",
  "ai",
  "review-style",
  "languages",
  "plugins",
  "about",
  "pro",
] as const;
/** A page of Settings, by the id the address has for it. */
export type SettingsPage = (typeof SETTINGS_PAGES)[number];
/** Pages under another, as the address writes them: `languages/typescript`. */
const SUB_PAGE = "/";
/** The pages whose rows open a drawer over them: a language's, a plugin's. */
const WITH_DRAWERS: ReadonlySet<SettingsPage> = new Set(["languages", "plugins"]);
/** What a page was called before it was renamed, or folded into a plugin drawer. */
const RENAMED: Record<string, SettingsPage> = {
  "language-servers": "languages",
  mcp: "ai",
  repositories: "bindings",
  commands: "bindings",
  configuration: "bindings",
  connections: "plugins",
  security: "plugins",
};
/** The Settings page an address names; Appearance for none, or one nit doesn't have. */
export const settingsPageOf = (word: string | null | undefined): SettingsPage => {
  const top = word?.split(SUB_PAGE)[0] ?? "";
  return SETTINGS_PAGES.find((p) => p === top) ?? RENAMED[top] ?? "appearance";
};
/** Pages folded into a plugin's drawer, as an old link names them. */
const FOLDED_DRAWER: Record<string, string> = { connections: "github" };
/** The drawer a Settings address opens over its page: `typescript` in `languages/typescript`. */
export const settingsDrawerOf = (word: string | null | undefined): string | null => {
  const [top, drawer] = word?.split(SUB_PAGE) ?? [];
  const folded = top ? FOLDED_DRAWER[top] : undefined;
  if (folded) return folded;
  return WITH_DRAWERS.has(settingsPageOf(top)) && drawer ? drawer : null;
};
/** The address's word for a Settings page, and the drawer open over it. */
export const settingsWord = (page: SettingsPage, drawer: string | null) =>
  WITH_DRAWERS.has(page) && drawer ? `${page}${SUB_PAGE}${drawer}` : page;
/** Side panel widths in px; saved in nit's database so every repo and reload keeps them. */
export type Widths = { files: number; outline: number };
/** The references and definition peek's height in px, saved with the widths. */
export type PeekHeight = number;

/** One line of the agent's live activity: a file it read or edited, or something it said. */
export type AgentActivity = { kind: "tool"; tool: string; target: string } | { kind: "text"; text: string };

/** A file outside the review, opened read-only from a definition or reference. */
export type Browse = { path: string; line: number; lines: number };
export type Style = "split" | "unified";

/** The questions a peek of places answers. */
export type Ask = "definition" | "type" | "implementations" | "callers";

/** The inline panel under a line for definitions, references, or picking which word to look up. */
export type Peek = {
  at: Point;
  path: string;
  status: "loading" | "ready" | "error";
  error?: string;
} & (
  | { kind: "pick"; mode: "references" | Ask; identifiers: { name: string; col: number }[] }
  | {
      kind: "definition";
      /** Which question: the definition, the type's, implementations, or callers. */
      what: Ask;
      name: string | null;
      results: Place[];
      /** Who answered: a language server, nit's own reading, or nobody yet. */
      source: "lsp" | "tree-sitter" | null;
      /** The server's signature for the name, its hover's first code line. */
      signature: string | null;
      /** Why there is no answer, when a server said. */
      note?: string;
    }
  | {
      kind: "references";
      name: string;
      changed: Place[];
      untouched: Place[];
      text: Place[];
      truncated: boolean;
    }
);

/** What a conflict was resolved to, and how: a side, both in an order, or typed. */
export type ConflictPick = {
  text: string;
  how: "ours" | "theirs" | "ours-theirs" | "theirs-ours" | "edited" | "rule";
  /** For "rule": the rule's name. */
  rule?: string;
};

export type ConflictSession = {
  path: string | null;
  /** The conflict in focus, counted within the file. */
  at: number;
  /** By path, one entry per conflict; null until something is picked. */
  picks: Record<string, (ConflictPick | null)[]>;
  /** The picks of a file as they were before each change, newest last. */
  undo: { path: string; picks: (ConflictPick | null)[] }[];
};

/** A person as People knows them: by their GitHub login, an email or their name. */
export type Who = { name: string; handle: string | null; email: string | null };

export type State = {
  data: ReviewData | null;
  /** The first load's steps so far; the last one is running until it is done. */
  loading: LoadStep[];
  error: { cause: unknown } | null;
  files: FileDiffMetadata[];
  current: number;
  style: Style;
  /** A changed picture shows its pixel diff instead of before and after. */
  imageDiff: boolean;
  sidebar: boolean;
  viewed: Set<string>;
  /** Changed files that aren't the change itself (generated, tests, docs). */
  categories: Record<string, FileCategory>;
  /** Files you marked viewed that have changed since: to look at again. */
  changedSinceViewed: Set<string>;
  /** The file whose diff shows only what changed since you viewed it. */
  sinceViewed: string | null;
  drafts: Draft[];
  /** Where the line cursor is, and where a range started (shift + arrows). */
  cursor: Point | null;
  anchor: Point | null;
  /**
   * The cursor while nobody has moved it yet (where a file opens) or after a click elsewhere: it
   * keeps its place for the keys, but isn't drawn. Any move puts a new point in `cursor`, and shows it.
   */
  quietCursor: Point | null;
  /** The diff on screen has room for two columns: Toggle split is off while it hasn't. */
  splitFits: boolean;
  editing: string | null;
  /** The comment last gone to: a new object each time, so going to it again brings it up again. */
  shown: { id: string } | null;
  focused: string | null;
  saving: Record<string, "saving" | "error">;
  palette: "all" | "files" | "symbols" | "line" | "bases" | null;
  peek: Peek | null;
  /** The review's version (a hash of its diff): what cached server data is keyed by. */
  rev: string;
  /** The people picked in People: their lines are marked in the diff, and their @-names copied. */
  picked: Who[];
  /** The person under the pointer in People: their lines are marked while it is. */
  pointedAt: Who | null;
  outlineOpen: boolean;
  /** The window is too narrow for side panels: the file tree and the outline open over the code. */
  narrow: boolean;
  /** In a narrow window, the panel open over the code. */
  overlay: "files" | "outline" | null;
  /** Focus mode (z): the diff alone in a column, the panels and the header's tools put away. Not saved. */
  focusMode: boolean;
  /** The tab beside the code in place of the outline: your comments, AI, or who knows the code. */
  beside: Beside | null;
  /** What the middle of the window shows. Part of the address, but for the files. */
  page: Page;
  /** The review being written, shared by the review sheet and the pull request panel. */
  reviewSummary: string;
  reviewVerdict: ReviewEvent;
  /** What is on its way to the pull request and what didn't go: `review-post-machine.ts` sets it. */
  post: Post;
  settingsOpen: boolean;
  /** A bug report being written, and the error it is about when one led to it. */
  report: { problem: Problem | null } | null;
  /** The release notes shown (`WhatsNew.tsx`): those after `from` up to `to` (this nit when null);
   * `upcoming` when `to` is a newer nit, not installed yet. */
  whatsNew: { from: string | null; to: string | null; upcoming: boolean } | null;
  /** nit's server has gone unanswered for a few seconds (`connection-service.ts`): the bar says so. */
  unreachable: boolean;
  /** nit is updating itself: the step it is on and when it began, as the server says. */
  updating: {
    stage: Extract<LiveEvent, { type: "update-progress" }>["stage"];
    done: number;
    total: number;
    since: number;
  } | null;
  /** Why the last update didn't happen, until the next try. */
  updateFailed: string | null;
  /** The update badge's popover is open. */
  updateOpen: boolean;
  /** The Settings page shown, by its id: part of the address, so Back and a reload keep it. */
  settingsPage: SettingsPage;
  /** The drawer open over the page, by its id: a language over Languages, a plugin over Plugins. */
  settingsDrawer: string | null;
  /** The search screen replaces the diff; its query lives in the URL (?search=…). */
  searchOpen: boolean;
  search: { query: string; regex: boolean; caseSensitive: boolean };
  /** The search text stays marked in the code you open from it, until Esc. */
  marking: boolean;
  /** Claude needs signing in; `retry` reruns what failed once it is. */
  signIn: { retry: (() => void) | null } | null;
  /** Your preferences (the settings screen), saved for every review. */
  prefs: Prefs;
  /** Conversations with Claude in this review, newest first. */
  asks: AskThread[];
  browse: Browse | null;
  /** The agent's current or last pass (crates/nit-agents/src/agent.rs), its live activity, the panel. */
  agent: AgentRun | null;
  agentActivity: AgentActivity[];
  /** The commit the Commits page shows; none for the newest. */
  pickedCommit: string | null;
  /** The box that submits your review, open from the title bar. */
  submitOpen: boolean;
  /** Which files the left pane lists; null until picked: the changed ones, or every file when nothing changed. */
  fileScope: "changed" | "all" | null;
  /** Claude's co-review or question in progress, or the last one. */
  job: Job | null;
  /** Each plugin's command running now, or the one that failed and why, by plugin. */
  pluginRuns: Record<string, PluginRun>;
  /** The review's security scan, once there is one. */
  security: SecurityScan | null;
  /** The scanners' findings are open in the status bar. */
  securityOpen: boolean;
  /** The lines an "Ask Claude" box is open on, before or between questions; `thread` shows that
   * conversation (one reopened from the list). */
  asking: { path: string; side: Side; start: number; end: number; thread?: string } | null;
  /** "agent" shows only the last pass's changes instead of the review's diff. */
  view: "review" | "agent" | "conflicts";
  /** With view "agent": what your coding agent changed for these answers instead. */
  changesOf: AnswerAt[] | null;
  /** Your coding agent's place in the review (`nit mcp`'s comments and reply). */
  desk: Desk;
  /** What your coding agent changed that you haven't looked at yet (agent-news.ts). */
  agentNews: AgentNews | null;
  /** The comment whose answer to your agent is being written. */
  answering: string | null;
  /** The conflict view: the file and conflict in focus, and what was picked for each conflict. */
  conflict: ConflictSession;
  /** A draft's lines being edited in the diff to make its suggestion (modules/comments/suggestion-service.ts). */
  suggesting: { draftId: string; path: string; start: number; end: number; ending: boolean } | null;
  widths: Widths;
  peekHeight: PeekHeight;
  /** The pull request and its existing threads; null until the first answer from the server. */
  github: GitHubState | null;
  /** The code changed underneath the review since it loaded: a marker until you refresh. */
  stale: Stale | null;
  /** Comments that arrived while the review was open, until you look at their thread. */
  freshComments: Set<string>;
  /** Files shown whole (every unchanged line expanded), by path. */
  fullFiles: Set<string>;
};

export const NOTHING_POSTED: Post = { sending: null, notPosted: null, held: false, refused: {} };

/** Where the page's address leads, so the first frame already has it open. */
const address = addressNow();

const initialState: State = {
  ...initialLayout(),
  // From the first frame, so no bar or pane is drawn only to go.
  focusMode: initialPreferences().focus && isCodeInAddress(address),
  data: null,
  // After what it took to open it, the page itself: it has loaded by now, and took as long as it took.
  loading: [...openedWith, { label: "Loading nit", startedAt: 0, done: true, ms: Math.round(performance.now()) }],
  error: null,
  files: [],
  current: 0,
  viewed: new Set(),
  changedSinceViewed: new Set(),
  sinceViewed: null,
  categories: {},
  drafts: [],
  cursor: null,
  anchor: null,
  quietCursor: null,
  splitFits: true,
  editing: null,
  shown: null,
  focused: null,
  saving: {},
  palette: null,
  peek: null,
  rev: "",
  picked: [],
  pointedAt: null,
  beside: null,
  ...placeOfPanel(address.panel),
  reviewSummary: "",
  reviewVerdict: "COMMENT",
  post: NOTHING_POSTED,
  settingsOpen: address.panel === "settings",
  report: null,
  whatsNew: null,
  unreachable: false,
  updating: null,
  updateFailed: null,
  updateOpen: false,
  settingsPage: settingsPageOf(address.panel === "settings" ? address.page : null),
  settingsDrawer: settingsDrawerOf(address.panel === "settings" ? address.page : null),
  searchOpen: address.search !== null,
  search: address.search ?? { query: "", regex: false, caseSensitive: false },
  marking: false,
  signIn: null,
  asks: [],
  prefs: initialPreferences(),
  browse: null,
  agent: null,
  agentActivity: [],
  pickedCommit: null,
  submitOpen: false,
  fileScope: null,
  job: null,
  pluginRuns: {},
  security: null,
  securityOpen: false,
  asking: null,
  view: "review",
  changesOf: null,
  desk: { listening: false, working: [] },
  agentNews: null,
  answering: null,
  conflict: { path: null, at: 0, picks: {}, undo: [] },
  suggesting: null,
  github: null, // a review's page starts from the one you last saw (main.tsx)
  stale: null,
  freshComments: new Set(),
  fullFiles: new Set(),
};

/** The page's one store; each service is handed it, narrowed to the slice it owns. */
export const store = new Store<State>(initialState);
export const getState = () => store.get();
export const setState = (patch: StatePatch<State>) => store.set(patch);
export const useStore = <T>(select: (s: State) => T): T => useStoreSelector(store, select);
const sameItems = <T>(a: readonly T[], b: readonly T[]) =>
  a === b || (a.length === b.length && a.every((x, i) => x === b[i]));
/**
 * A list read from the store, re-rendered only when an item in it changes. Typing a comment
 * rebuilds `drafts` on each key: a read of the findings alone, say, doesn't draw again for it.
 */
export const useStoreList = <T>(select: (s: State) => T[]) => useStoreSelector(store, select, sameItems);
/** Calls `listener` after every change; the result stops it. */
export const subscribeToStore = (listener: () => void) => {
  const subscription = store.onDidChange(listener);
  return () => subscription.dispose();
};

/** GitHub has answered with the pull request and its threads. */
export type ReadyGitHub = Extract<GitHubState, { status: "ready" }>;
export const readyGitHub = (s: Pick<State, "github">): ReadyGitHub | null =>
  s.github?.status === "ready" ? s.github : null;

/** The pull request's review thread with this id, once GitHub has answered. */
export const threadOf = (s: Pick<State, "github">, id: string | null) =>
  id === null ? undefined : readyGitHub(s)?.threads.find((t) => t.id === id);

/** What AI is doing now, a pass or a job, by its id. */
export const runningIdOf = (s: Pick<State, "agent" | "job">) =>
  s.agent?.state === "running" ? s.agent.id : s.job?.state === "running" ? s.job.id : null;

/** AI is applying comments or doing a job. */
export const isAiBusy = (s: Pick<State, "agent" | "job">) => runningIdOf(s) !== null;

/**
 * Why something didn't post: `said` leads ("Not posted."), `why` follows; `signIn` offers GitHub's
 * sign-in. `fetch`: its lines couldn't be checked against the pull request's newest commit, which a
 * retry fetches first.
 */
export type NotPosted = { said: string; why: string; signIn?: boolean; fetch?: boolean };

/** What the page knows of posting: what is on its way (one post at a time), and what didn't go. */
export type Post = {
  /** Why the last Submit review didn't post, until the next try. */
  notPosted: NotPosted | null;
  /** Comments wait in your pending review on GitHub: submitting again publishes them. */
  held: boolean;
  /** Comments that didn't post, by id, until they are tried again. */
  refused: Record<string, NotPosted>;
} & { sending: "review" | { comment: string } | null };
