// Written by `cargo test -p nit-app wire` from crates/nit-app/src/types.rs: change the Rust, never this file.
import type { GitHubState } from "./github";

/**
 * What the agent did with one draft comment.
 */
export type AgentOutcome = {
  id: string;
  status: OutcomeStatus;
  note: string;
};

/**
 * One agent pass over the drafts, kept per review so results and undo outlive a restart.
 */
export type AgentRun = {
  id: string;
  drafts: Array<string>;
  startedAt: number;
  endedAt: number | null;
  state: RunState;
  /**
   * The snapshot trees before and after (`nit-repo`'s snapshot.rs).
   */
  before: string;
  after: string | null;
  files: Array<ChangedFile>;
  outcomes: Array<AgentOutcome>;
  error: string | null;
  /**
   * What the failure needs from you before it can run again, when the page can offer it.
   */
  needs?: Needs;
  costUsd: number | null;
  /**
   * The agent's session, resumed by the next pass.
   */
  sessionId: string | null;
};

/**
 * What Settings → AI picked, or what `auto` would take, whether or not it can run now.
 */
export type AiChoice = {
  runs: AiWay;
  /**
   * Whose API key it runs on; none on a subscription or an agent's own sign-in.
   */
  key: KeyProvider | null;
};

/**
 * How AI runs now (`/api/ai/runs`, `nit status`).
 */
export type AiRuns = {
  /**
   * None when nothing can run, and `why` says what is missing.
   */
  runs: AiWay | null;
  /**
   * nit's own engine's provider, as a person reads it, when `runs` is `nit`.
   */
  provider: string | null;
  why: string;
  chosen: AiChoice;
};

/**
 * What runs AI: nit's own engine on an API key, Claude Code, Codex, or another agent over ACP.
 */
export type AiWay = "nit" | "claude" | "codex" | "acp";

/**
 * A conversation with the agent about some lines, kept for the review.
 */
export type AskThread = {
  id: string;
  path: string;
  side: Side;
  start: number;
  end: number;
  turns: Array<AskTurn>;
  /**
   * The agent's session, so a follow-up continues the same conversation.
   */
  sessionId: string | null;
  updatedAt: number;
  /**
   * The lines' text when asked, to follow them when the file changes.
   */
  anchor: Array<string>;
  /**
   * The lines are gone from the file: kept to read, but no longer placed or continued.
   */
  outdated?: boolean;
};

export type AskTurn = {
  question: string;
  answer: string;
  at: number;
};

/**
 * How an agent signs in, as the page spells it (config.toml says `account` and `api-key`): its
 * own login, or the API key saved in nit (your keychain).
 */
export type Auth = "login" | "apiKey";

/**
 * An agent's sign-in, as the page sees it (`AuthStatus` and `CodexStatus`).
 */
export type AuthStatus = {
  installed: boolean;
  loggedIn: boolean;
  method: string | null;
  /**
   * Who is signed in, by the agent's own words (an email or an account name); `None` when the
   * agent doesn't say. nit compares this to an account's `signed-in-as`.
   */
  account: string | null;
  /**
   * An API key is saved in nit (your keychain). The key itself never leaves the server.
   */
  hasKey: boolean;
};

/**
 * A file a change touched: git's status letter, and its path.
 */
export type ChangedFile = {
  status: string;
  path: string;
};

/**
 * Something a co-review looked into and let go, with why it is fine.
 */
export type Cleared = {
  path: string;
  line: number | null;
  concern: string;
  why: string;
  evidence: Array<string>;
};

/**
 * What a co-review did, kept per review whether or not it proposed anything: an empty review
 * reads as "covered, nothing to raise". Every path in it was checked against the diff.
 */
export type CoReview = {
  at: number;
  /**
   * How many files the change had when it was reviewed.
   */
  files: number;
  found: number;
  dropped: Array<Dropped>;
  summary: string | null;
  covered: Array<Covered>;
  traced: Array<Traced>;
  cleared: Array<Cleared>;
  /**
   * What the reviewer still couldn't verify after nit sent it back to check (`coreview::open`).
   */
  unchecked: Array<Unchecked>;
  /**
   * Changed behaviour no test in the change touches, by nit's own reading: about the tests,
   * not something the reviewer failed to check.
   */
  untested: Array<Unchecked>;
  /**
   * Changed code the reviewer did not say it read (generated files and docs don't count).
   */
  unread: Array<string>;
  guidelines: JobGuidelines;
  /**
   * The focus it was asked for.
   */
  lens: Lens;
  /**
   * The commit it reviewed: the next one reviews only what came after it.
   */
  head: string;
  /**
   * It reviewed only the changes since this commit, the last co-review's.
   */
  since: string | null;
  /**
   * Earlier proposals the commits since resolved, taken off the diff.
   */
  resolved: Array<ResolvedNote>;
  /**
   * What it thought of how the change is built.
   */
  structure: Structure;
  /**
   * What it made of each of the scanners' findings it was given: whether it matters in this
   * code.
   */
  security: Array<SecurityVerdict>;
};

/**
 * How the code under review changed since the page loaded it: told to the page as a stale
 * marker, never applied on its own.
 */
export type CodeChange = {
  /**
   * New commits on the head (or on HEAD, locally).
   */
  commits: number;
  /**
   * The head was rewritten: a force-push, a rebase, an amend.
   */
  forcePushed: boolean;
  /**
   * The base moved: its merge base with the head is another commit.
   */
  baseMoved: boolean;
  /**
   * Files changed in the working tree.
   */
  files: boolean;
  /**
   * When all of it came while your coding agent was on your comments: the files it changed.
   * Empty when the change is yours, or partly.
   */
  agent: Array<string>;
};

/**
 * A changed file a co-review read, and what it checked there.
 */
export type Covered = {
  path: string;
  note: string;
};

/**
 * Why the reviewer dismissed a finding. Only `Wrong` says co-review was mistaken; `Handled`
 * says nothing about it at all.
 */
export type DismissReason = "wrong" | "noise" | "handled";

export type Draft = {
  id: string;
  path: string;
  side: Side;
  start: number;
  end: number;
  body: string;
  /**
   * Replacement text for lines start..end on the additions side.
   */
  suggestion: string | null;
  /**
   * The commented lines' text when the draft was written, to re-anchor it later.
   */
  anchor: Array<string>;
  /**
   * A reply to an existing GitHub review thread (its id), posted with the review.
   */
  replyTo: string | null;
  /**
   * Set while this is Claude's proposal: never posted or applied until accepted.
   */
  proposal: Proposal | null;
  /**
   * The thread with your coding agent under it, oldest first: its answers and yours. nit
   * writes it, never the page.
   */
  replies: Array<Reply>;
  createdAt: number;
  updatedAt: number;
};

export type Dropped = {
  reason: string;
  body: string;
};

export type FileCategory = "generated" | "test" | "docs" | "formatting";

export type FileContents = {
  old: string | null;
  new: string | null;
};

/**
 * A few files that belong together, in the order to read them.
 */
export type GuideChapter = {
  title: string;
  why: string;
  files: Array<string>;
};

export type GuidelineQuote = {
  file: string;
  quote: string;
};

/**
 * Where the repository's pages are on its host, read from git alone: the origin's address
 * says it, with no sign-in and no API.
 */
export type HostWeb = {
  /**
   * The repository's page: `https://host/owner/name`.
   */
  url: string;
  /**
   * How the host writes its addresses; an unknown host is taken to write them as GitHub does.
   */
  kind: "github" | "gitlab" | "bitbucket" | "gitea";
  /**
   * The host's name: `github.com`.
   */
  host: string;
  /**
   * A commit of this branch the host has, for a link to a file's lines; none when the branch
   * was never pushed.
   */
  commit: string | null;
  /**
   * The branch, when one is checked out and pushed.
   */
  branch: string | null;
  /**
   * The pull request the review was opened for.
   */
  pr: number | null;
};

export type Job = {
  id: string;
  kind: JobKind;
  state: "running" | "done" | "stopped" | "failed";
  startedAt: number;
  endedAt: number | null;
  error: string | null;
  /**
   * What the failure needs from you before it can run again, when the page can offer it.
   */
  needs?: Needs;
  /**
   * review: proposals kept, and findings dropped by nit's checks (with why).
   */
  found: number;
  dropped: Array<Dropped>;
  summary: string | null;
  /**
   * ask: where, the question, and the answer as it streams.
   */
  at: Place | null;
  question: string | null;
  answer: string;
  /**
   * ask: the session a follow-up question continues.
   */
  sessionId: string | null;
  guidelines: JobGuidelines;
  /**
   * review: what it covered, once it is done.
   */
  report: CoReview | null;
  /**
   * review: how far it is, while it runs.
   */
  progress: JobProgress | null;
};

/**
 * The guidelines a job had: in the prompt, and listed for it to read.
 */
export type JobGuidelines = {
  inline: Array<string>;
  indexed: number;
};

/**
 * What a read-only job is for: a co-review, a question about some lines, the reading guide, or
 * rules for REVIEW.md from past reviews.
 */
export type JobKind = "review" | "ask" | "guide" | "learn";

/**
 * How far a co-review is: the parts a large change is reviewed in, and the changed files read.
 */
export type JobProgress = {
  parts: number;
  /**
   * Parts finished.
   */
  done: number;
  /**
   * Changed files read so far, by any part.
   */
  read: number;
  /**
   * Those files, in the order they were first read.
   */
  seen: Array<string>;
  /**
   * Changed files the parts review.
   */
  files: number;
};

/**
 * Whose API an API key is for.
 */
export type KeyProvider = "anthropic" | "openai" | "compatible";

/**
 * What a co-review looks hardest at; `general` is everything.
 */
export type Lens = "general" | "structure" | "security" | "data" | "api" | "performance" | "risks";

/**
 * The live stream every open page hears over `/api/live`.
 */
export type LiveEvent =
  | {
    "type": "run";
    run: AgentRun;
  }
  | {
    "type": "job";
    job: Job;
  }
  | {
    "type": "delta";
    text: string;
  }
  | {
    "type": "text";
    text: string;
  }
  | {
    "type": "tool";
    tool: string;
    target: string;
  }
  | {
    "type": "stale";
    /**
     * How many changes to the working tree were seen when it was found: a load that
     * includes as many (`ReviewData::seen`) has it. None for a change on GitHub, which
     * only a refresh brings here.
     */
    seen: number | null;
    /**
     * New commits on the head (or on HEAD, locally).
     */
    commits: number;
    /**
     * The head was rewritten: a force-push, a rebase, an amend.
     */
    forcePushed: boolean;
    /**
     * The base moved: its merge base with the head is another commit.
     */
    baseMoved: boolean;
    /**
     * Files changed in the working tree.
     */
    files: boolean;
    /**
     * When all of it came while your coding agent was on your comments: the files it changed.
     * Empty when the change is yours, or partly.
     */
    agent: Array<string>;
  }
  | { "type": "conflicts" }
  | {
    "type": "github";
    /**
     * nit-repo's `github::State`, written to the page by its own test (`github.ts`).
     */
    github: GitHubState;
  }
  | {
    "type": "drafts";
    drafts: Array<Draft>;
  }
  | {
    "type": "desk";
    listening: boolean;
    working: Array<string>;
  }
  | {
    "type": "viewed";
    paths: Array<string>;
    viewed: boolean;
  }
  | {
    "type": "viewed-refused";
    reason: string;
  }
  | { "type": "config" }
  | {
    "type": "settings";
    prefs: Prefs;
    theme: unknown;
  }
  | {
    "type": "hello";
    version: string;
    build: string;
  }
  | {
    "type": "update";
    current: string;
    latest: string;
    install: "binary" | "brew" | "source";
    auto: boolean;
  }
  | {
    "type": "update-progress";
    stage: "start" | "download" | "install" | "brew" | "brew-download" | "restart";
    done: number;
    total: number;
    since: number;
  }
  | {
    "type": "update-failed";
    reason: string;
  }
  | {
    "type": "notify";
    title: string;
    body: string;
    to: string;
  }
  | {
    "type": "plugin";
    run: PluginRun;
  }
  | {
    "type": "security";
    scan: SecurityScan;
  };

/**
 * What a failed job or agent run needs from you: a sign-in, or a new key.
 */
export type Needs = "claude-sign-in" | "codex-sign-in" | "openai-key";

/**
 * Whether the agent changed the code for a comment, left it, or has a question about it.
 */
export type OutcomeStatus = "done" | "skipped" | "question";

/**
 * A file's part of a review's patch, as the file list has it: its header (up to the first hunk)
 * and how many lines it adds and removes.
 */
export type PatchFile = {
  head: string;
  add: number;
  del: number;
};

export type Place = {
  path: string;
  side: Side;
  start: number;
  end: number;
};

/**
 * What went wrong, in the kinds nit shows the same way for every plugin.
 */
export type PluginFault = {
  kind: PluginFaultKind;
  /**
   * The plugin's own words, or the error Lua gave.
   */
  message: string;
  /**
   * `rate_limited`: when to try again, in ms since the epoch.
   */
  retryAt: number | null;
};

export type PluginFaultKind = "signed_out" | "forbidden" | "not_found" | "rate_limited" | "offline" | "unavailable" | "invalid" | "failed" | "too_long" | "stopped";

/**
 * One run of a plugin's command, as the status bar shows it.
 */
export type PluginRun = {
  id: string;
  /**
   * The plugin's name, as its folder and its spec say it: `linear`.
   */
  plugin: string;
  /**
   * The plugin as a person reads it: `Linear`.
   */
  label: string;
  /**
   * The command's id (`linear.open`) and its title.
   */
  command: string;
  title: string;
  state: PluginRunState;
  startedAt: number;
  /**
   * The trace the run is part of (W3C, 32 hex digits): the page's span for it, and every line
   * the run wrote in the plugin's log.
   */
  traceId: string;
  /**
   * What the command said it's doing (`ctx:progress`), while it runs.
   */
  progress: string | null;
  /**
   * Why it couldn't do it, when `state` is `failed`.
   */
  fault: PluginFault | null;
};

export type PluginRunState = "running" | "done" | "failed" | "cancelled";

/**
 * Your preferences, shared by every review: the page's settings screen, field for field. The
 * page's `DEFAULT_PREFS` is written from `Prefs::default()`.
 */
export type Prefs = {
  /**
   * Code size in the diff and files, px.
   */
  fontSize: number;
  /**
   * The code font, by family name; empty is nit's mono stack.
   */
  codeFont: string;
  /**
   * Long lines wrap instead of scrolling sideways.
   */
  wrap: boolean;
  /**
   * A review opens in focus mode: the code alone.
   */
  focus: boolean;
  /**
   * Which colours added, removed and warnings take, for how you see them.
   */
  colorVision: "standard" | "red-green" | "blue-yellow";
  /**
   * Nothing slides, fades or spins; also when the system asks for it.
   */
  reduceMotion: boolean;
  /**
   * How changed lines are marked in the gutter.
   */
  indicators: "bars" | "classic" | "none";
  /**
   * How a changed line shows what changed in it: by syntax token (words where nit can't read
   * the language), by word, by character.
   */
  inlineChanges: "syntax" | "word" | "char" | "none";
  /**
   * The whole file beside its diff, changes and comments marked; without it the diff has a scrollbar.
   */
  minimap: boolean;
  /**
   * The function or class you're in stays at the top as you scroll.
   */
  stickyScroll: boolean;
  /**
   * Each line of a diff says who last changed it and when.
   */
  blame: boolean;
  /**
   * Claude Code's model, by the name Claude Code lists it under; `default` is its own choice.
   */
  model: string;
  effort: "default" | "low" | "medium" | "high" | "xhigh" | "max";
  /**
   * Co-review may propose nitpicks (at most two).
   */
  nits: boolean;
  /**
   * How Claude signs in: Claude Code's own login, or the API key saved in nit (your keychain).
   */
  auth: Auth;
  /**
   * Files set aside in the file list (and skipped by j/k); search and links still open them.
   */
  hideGenerated: boolean;
  hideTests: boolean;
  hideDocs: boolean;
  hideViewed: boolean;
  /**
   * Diff ignoring whitespace (git diff -w); files where only whitespace changed are set aside.
   */
  hideWhitespace: boolean;
  /**
   * Changes that only move line breaks: a call reflowed over more lines.
   */
  hideLayout: boolean;
  /**
   * Those, where a trailing comma was also added or dropped.
   */
  hideTrailingCommas: boolean;
  /**
   * One-line imports put in another order.
   */
  hideImportOrder: boolean;
  /**
   * List files in the reading order (when there is one) instead of as a tree.
   */
  guided: boolean;
  /**
   * What runs AI (questions, the reading order, co-review, applying comments): an API key
   * (`nit`), Claude Code, Codex, or any agent that speaks ACP. `auto`: an API key when a key or
   * a model server is saved for it, else Claude Code.
   */
  reviewer: Reviewer;
  /**
   * The account that runs AI everywhere, over `reviewer`; empty is none.
   */
  aiAccount: string;
  /**
   * Whose API nit's own engine calls; `auto` is the first saved: Anthropic, `OpenAI`, a model
   * server.
   */
  nitProvider: "auto" | KeyProvider;
  /**
   * The model, as the provider names it; empty is Claude Opus on Anthropic.
   */
  nitModel: string;
  /**
   * A server that speaks `OpenAI`'s chat API, up to its version: `http://localhost:11434/v1`.
   */
  nitUrl: string;
  nitEffort: "default" | "low" | "medium" | "high" | "xhigh" | "max";
  /**
   * How Codex signs in: its own login (`codex login`), or the `OpenAI` key saved in nit.
   */
  codexAuth: Auth;
  /**
   * A Codex model name; empty is Codex's own default.
   */
  codexModel: string;
  codexEffort: "default" | "low" | "medium" | "high" | "xhigh";
  /**
   * The agent nit knows by name (`opencode`, `antigravity-acp`), when `reviewer` is `acp`; empty to
   * use `acp_command`.
   */
  acpAgent: string;
  /**
   * The command of an ACP agent nit doesn't know by name: `my-agent --acp`.
   */
  acpCommand: string;
  /**
   * The ACP agent's model, as the agent names it; empty is its own.
   */
  acpModel: string;
  /**
   * How hard the ACP agent thinks, as the agent names it; empty is its own.
   */
  acpEffort: string;
  /**
   * How often an open pull request is checked for changes, in seconds; 0 is off.
   */
  pollSeconds: number;
  /**
   * Files marked viewed are kept the same here and on the pull request.
   */
  syncViewed: boolean;
  /**
   * The least severe security finding shown, from any scanner.
   */
  securitySeverity: "low" | "medium" | "high" | "critical";
};

/**
 * Why Claude proposed a comment: what it checked, and the rule it relies on.
 */
export type Proposal = {
  verdict: Verdict;
  severity: Severity;
  /**
   * The input or state that makes it fail.
   */
  trigger: string | null;
  /**
   * `file:line` places read to support it.
   */
  evidence: Array<string>;
  /**
   * The project guideline it cites, quoted from the base branch.
   */
  guideline: GuidelineQuote | null;
  /**
   * `structure` for how the change is built (duplication, a function doing two jobs, a
   * needless abstraction); none for what it does.
   */
  kind?: "structure";
  /**
   * The reviewer dismissed it. It is kept, folded where it was, as a resolved thread is on
   * GitHub: never posted, and there to come back to.
   */
  dismissed?: boolean;
  /**
   * Why the reviewer dismissed it, when they said.
   */
  reason?: DismissReason;
};

/**
 * One message under a comment, between you and your coding agent (`nit mcp`'s `reply`).
 */
export type Reply = {
  from: "agent" | "you";
  body: string;
  at: number;
  /**
   * The agent's: the files it changed since its last answer, and the snapshots around them,
   * for what changed.
   */
  files?: Array<ChangedFile>;
  before?: string;
  /**
   * Set when what it changed was kept, for `/api/drafts/{id}/changes`.
   */
  after?: string;
};

/**
 * An earlier proposal that commits pushed since resolved, as it read.
 */
export type ResolvedNote = {
  path: string;
  line: number;
  body: string;
};

export type ReviewData = {
  /**
   * Where the repository is on its host; none without an origin nit can read.
   */
  web: HostWeb | null;
  repo: string;
  branch: string;
  base: string;
  /**
   * The base is the origin's default branch, taken because the host wasn't asked which
   * branch the pull request is against.
   */
  baseAssumed: boolean;
  mergeBase: string;
  /**
   * Each file's part of the patch, in the patch's order.
   */
  files: Array<PatchFile>;
  /**
   * The whole patch, when it is small enough to send with the list; a bigger one is fetched
   * apart, by its fingerprint.
   */
  patch: string | null;
  /**
   * The patch's fingerprint: the same patch has the same one.
   */
  rev: string;
  /**
   * The page said it has this patch (`have`): the file list and the patch aren't sent again.
   */
  same: boolean;
  /**
   * How many changes to the working tree this review includes; none when another branch is
   * checked out, which it can't follow.
   */
  seen: number | null;
  drafts: Array<Draft>;
  /**
   * Changed files that aren't the change itself: generated, tests, docs (others are code).
   */
  categories: Record<string, FileCategory>;
  /**
   * Files marked viewed whose diff hasn't changed since.
   */
  viewed: Array<string>;
  /**
   * Files marked viewed whose diff has changed since: to look at again.
   */
  changedSinceViewed: Array<string>;
  asks: Array<AskThread>;
  /**
   * The reading order for the files, if one was asked for.
   */
  guide: Array<GuideChapter> | null;
  /**
   * The last co-review of this review, when there was one.
   */
  coreview: CoReview | null;
};

/**
 * What runs AI. `auto`: nit's own engine when a key or a model server is saved for it, else
 * Claude Code, as before there was an engine.
 */
export type Reviewer = "auto" | "nit" | "claude" | "codex" | "acp";

/**
 * Where a job or an agent pass is, in the same lowercase word on the wire and in the store.
 */
export type RunState = "running" | "done" | "stopped" | "failed" | "undone";

/**
 * One scanner's run in a review's scan.
 */
export type ScannerRun = {
  /**
   * `trivy`, `gitleaks`; a plugin's `<plugin>.<id>`; GitHub's `dependabot` and
   * `code-scanning`. Each finding names its scanner by it.
   */
  id: string;
  /**
   * What the page calls it: `Trivy`, `Dependabot`.
   */
  name: string;
  source: ScannerSource;
  state: ScannerState;
  /**
   * How long it took, once it ended.
   */
  tookMs: number | null;
  /**
   * Its findings in the changed files.
   */
  found: number;
  /**
   * `failed`, `no_access`, `disabled`: what went wrong, in plain words.
   */
  error: string | null;
  /**
   * The way out, as a command to run: `missing`, the one that installs it; `no_access`, the
   * one that gives your sign-in the scope.
   */
  fix: string | null;
  /**
   * Where to read more: how to install it, or the page that turns GitHub's alerts on.
   */
  link: string | null;
};

/**
 * Where a scanner comes from.
 */
export type ScannerSource = "nit" | "plugin" | "github";

export type ScannerState = "off" | "missing" | "needs_database" | "running" | "done" | "failed" | "no_access" | "disabled";

/**
 * One thing a scanner found, on the lines it names.
 */
export type SecurityFinding = {
  /**
   * The scanner that found it, by its id.
   */
  scanner: string;
  path: string;
  line: number;
  end: number;
  severity: SecurityLevel;
  /**
   * Its rule: a CVE, a secret's kind, a misconfiguration's id.
   */
  rule: string;
  title: string;
  /**
   * Where it's explained, when the scanner says.
   */
  url: string | null;
};

export type SecurityLevel = "critical" | "high" | "medium" | "low";

/**
 * The review's security scan, as the page shows it: every scanner nit knows or a plugin adds,
 * each with how its run stands, GitHub's alerts beside them, and what they found together.
 */
export type SecurityScan = {
  /**
   * Counts each change to the review's scan, from when the server started in ms since 1970:
   * news can pass the answer that started it, and the page keeps the later one.
   */
  seq: number;
  /**
   * The patch and settings it was for: a scan for another patch is an old one.
   */
  key: string;
  /**
   * When it started, in ms since the epoch.
   */
  startedAt: number;
  /**
   * Each scanner, in the order Settings lists them.
   */
  scanners: Array<ScannerRun>;
  /**
   * What they found in the changed files (in every file with `[security] everything`), worst
   * first.
   */
  findings: Array<SecurityFinding>;
  /**
   * Findings in files the change doesn't touch, not listed.
   */
  outside: number;
};

/**
 * A co-review's word on one scanner's finding, matched to it by scanner, path and rule: a
 * scanner can't tell whether the code reaches what it found, and the co-review read whether it
 * does.
 */
export type SecurityVerdict = {
  scanner: string;
  path: string;
  rule: string;
  matters: boolean;
  why: string;
};

export type Severity = "important" | "nit";

export type Side = "additions" | "deletions";

/**
 * What a co-review thought of how the change is built: a line always, and what it noticed.
 */
export type Structure = {
  said: string;
  notes: Array<StructureNote>;
};

/**
 * One thing about the change's structure, short of a comment.
 */
export type StructureNote = {
  path: string | null;
  line: number | null;
  note: string;
};

/**
 * What a co-review followed beyond the diff ("the 6 callers of `resolveToken`"), and where.
 */
export type Traced = {
  what: string;
  evidence: Array<string>;
};

/**
 * Something a co-review could not verify.
 */
export type Unchecked = {
  path: string | null;
  what: string;
};

/**
 * `CONFIRMED`: the evidence was read. `PLAUSIBLE`: one unverified assumption, asked as a question.
 */
export type Verdict = "CONFIRMED" | "PLAUSIBLE";

export const DEFAULT_PREFS: Prefs = {
  "fontSize": 12.5,
  "codeFont": "",
  "wrap": false,
  "focus": false,
  "colorVision": "standard",
  "reduceMotion": false,
  "indicators": "bars",
  "inlineChanges": "syntax",
  "minimap": true,
  "stickyScroll": true,
  "blame": false,
  "model": "default",
  "effort": "default",
  "nits": true,
  "auth": "login",
  "hideGenerated": true,
  "hideTests": false,
  "hideDocs": false,
  "hideViewed": false,
  "hideWhitespace": false,
  "hideLayout": false,
  "hideTrailingCommas": false,
  "hideImportOrder": false,
  "guided": true,
  "reviewer": "auto",
  "aiAccount": "",
  "nitProvider": "auto",
  "nitModel": "",
  "nitUrl": "",
  "nitEffort": "default",
  "codexAuth": "login",
  "codexModel": "",
  "codexEffort": "default",
  "acpAgent": "",
  "acpCommand": "",
  "acpModel": "",
  "acpEffort": "",
  "pollSeconds": 30,
  "syncViewed": true,
  "securitySeverity": "low"
};
