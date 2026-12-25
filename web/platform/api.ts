import { Emitter } from "../base/event";
import { isUnreachable } from "./errors";
import type { Revert } from "./lines";
import { questions } from "./questions";
import type {
  AgentChoices,
  AgentRun,
  AskThread,
  AuthStatus,
  Bases,
  CommandSettings,
  ConflictChecks,
  ConflictFile,
  Conflicts,
  Desk,
  Draft,
  FileContents,
  GitHubAccount,
  GitHubState,
  Impact,
  Introduced,
  Job,
  KnownAgent,
  Lens,
  Location,
  MergeCheck,
  OutsideSource,
  PostResult,
  Prefs,
  Rating,
  RemovedMatch,
  ReviewData,
  ReviewEvent,
  SearchResult,
  Side,
  Symbol as Sym,
  TokenDiff,
} from "./types";
import type { UpdateStatus } from "./updateService";

/**
 * The review this page is for: its address on nit's server, `/r/<id>`, before every request it
 * makes. Empty on the Launchpad and Settings, whose requests are nit's own.
 */
export const base = location.pathname.match(/^\/r\/[^/]+/)?.[0] ?? "";

/** This page's review, by its id; null on the Launchpad and Settings. */
export const pageReview = base ? base.slice("/r/".length) : null;

/** Where to ask what one repository decides: a review of it, by id; this page's review by default. */
const at = (review?: string | null) => (review ? `/r/${review}` : base);

/** AI features are part of nit Pro and this nit is Community: the server's reason, for a toast. */
export class Locked extends Error {
  constructor(
    message: string,
    readonly reason: string,
  ) {
    super(message);
  }
}

/** A request to nit's server itself (not to a review): the licence, updates. */
const unreachable = new Emitter<void>();
/** A request found no server to answer it. */
export const onDidNotReach = unreachable.event;

async function request<T>(method: string, url: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const res = await fetch(url, {
    method,
    signal,
    headers: method === "GET" ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  }).catch((error: unknown) => {
    if (isUnreachable(error)) unreachable.fire();
    throw error;
  });
  return read<T>(res.status, await res.json().catch(() => ({})));
}

/** What an answer holds, or its error thrown. */
function read<T>(status: number, body: unknown): T {
  if (status >= 200 && status < 300) return body as T;
  const { error, locked } = (body ?? {}) as { error?: string; locked?: { locked?: string } };
  if (status === 402) throw new Locked(error ?? "AI features are part of nit Pro.", locked?.locked ?? "");
  throw new Error(error ?? `HTTP ${status}`);
}

/** A request about this page's review. */
const call = <T>(method: string, url: string, body?: unknown) => request<T>(method, base + url, body);

/**
 * A question about this page's review, answered over its live connection, so a slow one holds up
 * no other (`questions.ts`); as a request while that connection is down. `signal` drops it.
 */
async function ask<T>(url: string, signal?: AbortSignal): Promise<T> {
  const answer = await questions.ask(url, signal);
  return answer ? read<T>(answer.status, answer.body) : request<T>("GET", base + url, undefined, signal);
}

/** Community or Pro, and why: `License::edition` on the server. */
export type Edition =
  | { edition: "pro"; reason: "key"; plan: string; product: string; checkedAt: number }
  /** The subscription ended after a year or more: this version, released before it did, is kept. */
  | { edition: "pro"; reason: "kept"; plan: string; product: string; endedAt: number }
  /** A build of your own, not a published release: it asks for no key. */
  | { edition: "pro"; reason: "local" }
  /** `no-key`: nothing activated here; the free trial (Dodo's) gives a key. `clock-back`: this
   * machine's clock went back since Dodo last answered; a check online puts it right. */
  | { edition: "community"; locked: "no-key" | "key-invalid" | "offline" | "unchecked" | "clock-back" }
  /** The subscription ended before this version came out; the versions from before keep Pro. */
  | { edition: "community"; locked: "updates-ended"; endedAt: number };

/** A setting of config.toml as GET /api/config lists it (crates/nit/src/app/conf.rs `entries`). */
export type PackageInfo = {
  eco: string;
  name: string;
  latest: string | null;
  description: string | null;
  license: string | null;
  deprecated: string | null;
  links: { label: string; url: string }[];
};

export type ConfigSetting = {
  key: string;
  group: string;
  type: "boolean" | "number" | "integer" | "string" | "enum" | "array";
  values?: unknown[];
  minimum?: number;
  maximum?: number;
  default: unknown;
  doc: string;
  value: unknown;
  /** The value differs from the default. */
  changed: boolean;
  /** `user`: the key is written in the file. */
  from: "user" | "default";
  error?: string;
};
/** Something wrong in config.toml; `key` is empty for the file as a whole. */
export type ConfigProblem = { key: string; line: number | null; message: string };

/**
 * `/api/notifications`: the system this nit runs on, and whether it shows nit's notifications:
 * `allowed`, `not-asked` (it asks the first time), `denied` (turned off for nit in the system's
 * settings), or `unavailable` (nothing to show them: an open tab stands in).
 */
/** How AI runs now (`nit_ai::jobs::decided`): `runs` is null when nothing can, and `why` says what is missing. */
export type AiRuns = { runs: "nit" | "claude" | "codex" | "acp" | null; provider?: string | null; why: string };

export type NotificationStatus = { os: string; reach: "allowed" | "not-asked" | "denied" | "unavailable" };

/** `/api/about`: this nit, a newer release if one is out, and whether it starts at login (`daemon/update.rs`). */
export type AboutNit = {
  version: string;
  install: "binary" | "brew" | "source";
  latest: string | null;
  /** nit is set to install updates itself (`updates.auto-install`). */
  auto: boolean;
  /** False when `NIT_NO_UPDATE_CHECK=1` turned the hourly check off. */
  checks: boolean;
  /** nit starts at login. */
  service: boolean;
  /** Starting at login is to be offered: you have reviewed something, and weren't asked. */
  offerLogin: boolean;
  /** The nit answering: another one after an update means the page loads again. */
  build: string;
  /** nit's own update, as the server holds it: under way, just done (this nit took over), or neither. */
  update: UpdateStatus["update"];
  /** The version whose notes were last shown, when this nit's haven't been. */
  notesFrom: string | null;
};

export type LicenseStatus = {
  edition: Edition;
  /** The key on this device, by its last four characters; the key itself stays in nit. */
  key: { last4: string; product: string; plan: string } | null;
  device: string;
  /** Where Buy goes. */
  buy: string;
  /** The keychain hasn't answered yet (a system prompt is open): `edition` isn't known, ask again. */
  keychainWaiting?: boolean;
};

/** A step the server reports while it builds the review: `start`, then `done` with what came of it. */
export type LoadEvent = { start?: string; done?: string; detail?: string; ms?: number };

/**
 * The review, as the first load asks for it: the server reports each step as it starts and ends,
 * one JSON line each, and the review comes last.
 */
/**
 * The lines of a stream as they arrive. A line is kept in pieces until its end: the review's
 * line is tens of megabytes for a big change, and looking for its end in all of it again at
 * each piece read it over and over.
 */
export async function* linesOf(body: ReadableStream<BufferSource>): AsyncGenerator<string> {
  const reader = body.pipeThrough(new TextDecoderStream()).getReader();
  let pieces: string[] = [];
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    let rest = value;
    for (let newline = rest.indexOf("\n"); newline !== -1; newline = rest.indexOf("\n")) {
      pieces.push(rest.slice(0, newline));
      yield pieces.join("");
      pieces = [];
      rest = rest.slice(newline + 1);
    }
    if (rest) pieces.push(rest);
  }
}

async function reviewSteps(hide: string[], onStep: (e: LoadEvent) => void): Promise<ReviewData> {
  const res = await fetch(`${base}/api/review?progress${hide.length ? `&hide=${hide.join(",")}` : ""}`);
  if (!res.ok || !res.body)
    return call<ReviewData>("GET", `/api/review${hide.length ? `?hide=${hide.join(",")}` : ""}`);
  for await (const text of linesOf(res.body)) {
    const line = JSON.parse(text) as LoadEvent & { review?: ReviewData; error?: string };
    if (line.review) return line.review;
    if (line.error) throw new Error(line.error);
    onStep(line);
  }
  throw new Error("nit stopped before the review was ready");
}

const q = (params: Record<string, string | number | undefined>) =>
  new URLSearchParams(
    Object.entries(params)
      .filter(([, v]) => v !== undefined)
      .map(([k, v]) => [k, String(v)]),
  );

export type At = { path: string; side: Side; line: number };

/** A review nit remembers, as the Launchpad lists it. */
export type RecentReview = {
  id: string;
  repo: string | null;
  folder: string;
  root: string;
  branch: string;
  base: string;
  title: string | null;
  pr: number | null;
  drafts: number;
  open: boolean;
  /** The AI work running in it now: a co-review, a question, a reading guide or applying comments. */
  running: "review" | "ask" | "guide" | "learn" | "apply" | null;
  openedAt: number;
  /** Off the list until it opens again, or is brought back. */
  archived: boolean;
  /** How much its change asked of a reviewer when nit last read it. */
  rating: Rating | null;
};

/** A pull request that asks for your review, and where nit can open it. */
export type Waiting = {
  pullRequests: WaitingPullRequest[];
  /** Those you reviewed that changed since. */
  changed?: WaitingPullRequest[];
  hosts: string[];
  /** The hosts you aren't signed in to. */
  signedOut?: string[];
  /** The hosts that couldn't be asked: their pull requests are the ones last heard of. */
  failed?: { host: string; why: string }[];
};

export type WaitingPullRequest = {
  repo: string;
  number: number;
  title: string;
  url: string;
  author: string;
  updatedAt: string;
  draft: boolean;
  /** A clone of its repository nit has reviewed in. */
  clone: string | null;
  /** The review already open for it. */
  review: string | null;
  /** On one that changed since you reviewed it: how you did, as GitHub names a review's state. */
  yourReview?: string;
};

export const api = {
  /** `check` has nit ask Dodo about the key now, not at its next daily check. */
  license: (check = false) => request<LicenseStatus>("GET", check ? "/api/license?check" : "/api/license"),
  /** Updates nit and restarts its server, as `nit update` does; false when one is already under way. */
  update: () => request<{ started: boolean }>("POST", "/api/update", {}),
  /** Whether this device's system shows nit's notifications (`daemon/notify.rs`). */
  notifications: () => request<NotificationStatus>("GET", "/api/notifications"),
  /** Asks the system whether nit may notify: on a Mac, macOS asks you, once. */
  askNotifications: () => request<NotificationStatus>("POST", "/api/notifications/ask", {}),
  /** Shows a notification now, whatever the switches say. */
  testNotification: () => request<NotificationStatus & { shown: boolean }>("POST", "/api/notifications/test", {}),
  /** Opens the system's settings for nit's notifications (a Mac's System Settings). */
  openSystemNotifications: () => request<{ ok: true }>("POST", "/api/notifications/system", {}),
  /** This page is (or isn't) the window in front: nit never notifies about what you are looking at. */
  focus: (focused: boolean) => request<{ ok: true }>("POST", "/api/focus", { focused }).catch(() => undefined),
  /** `check` has nit ask GitHub for a newer release now, not at its next hourly look. */
  about: (check = false) => request<AboutNit>("GET", check ? "/api/about?check" : "/api/about"),
  /** `CHANGES.md` as `version` has it: this nit's when null, else a newer release's. */
  changes: (version: string | null) =>
    request<{ version: string; text: string }>("GET", version ? `/api/changes/${version}` : "/api/changes"),
  setLoginService: (on: boolean) => request<{ service: boolean }>("POST", "/api/service", { on }),
  /** "No" to the offer to start at login: it isn't made again. */
  declineLogin: () => request<unknown>("POST", "/api/service/declined", {}),
  activateLicense: (key: string) => request<LicenseStatus>("POST", "/api/license/activate", { key }),
  deactivateLicense: () => request<LicenseStatus>("POST", "/api/license/deactivate", {}),
  /** The settings and theme the server puts in a page before first paint, as it would now (`boot_script`). */
  bootScript: () => fetch("/api/boot.js").then((r) => r.text()),
  launchpad: () => call<{ reviews: RecentReview[]; version: string }>("GET", "/api/launchpad"),
  archiveReview: (id: string, archived: boolean) =>
    call<{ ok: true }>("POST", `/api/launchpad/${id}/archive`, { archived }),
  /** Asked of nit itself, so a review's page can ask too. `fresh`: GitHub is asked now, for no kept answer. */
  waiting: (fresh = false) => request<Waiting>("GET", `/api/launchpad/waiting${fresh ? "?fresh=true" : ""}`),
  openReview: (clone: string, target?: string) => call<{ id: string }>("POST", "/api/open", { clone, target }),
  /** Opens a pull request a link names, in the folder nit last reviewed its repository in. */
  openPull: (host: string, repo: string, number: number) =>
    call<{ id: string }>("POST", "/api/open-pull", { host, repo, number }),
  agent: () => ask<{ run: AgentRun | null }>("/api/agent"),
  applyAgent: (ids?: string[]) => call<{ run: AgentRun }>("POST", "/api/agent/apply", { ids }),
  coreview: (lens: Lens = "general", scope: "new" | "all" = "new") =>
    call<{ job: Job }>("POST", "/api/coreview", { lens, scope }),
  guide: () => call<{ job: Job }>("POST", "/api/guide", {}),
  learn: () => call<{ job: Job }>("POST", "/api/learn", {}),
  ask: (b: { path: string; side: Side; start: number; end: number; question: string; followUp?: string | null }) =>
    call<{ job: Job }>("POST", "/api/ask", b),
  job: () => ask<{ job: Job | null }>("/api/agent/job"),
  /** What co-review has learned from the proposals dismissed in this repository: a summary, and how many. */
  learned: (review?: string | null) => request<{ lines: string[]; count: number }>("GET", `${at(review)}/api/learned`),
  clearLearned: (review?: string | null) => request<{ ok: true }>("DELETE", `${at(review)}/api/learned`),
  asks: () => ask<AskThread[]>("/api/asks"),
  deleteAsk: (id: string) => call<{ ok: true }>("DELETE", `/api/asks/${encodeURIComponent(id)}`),
  auth: () => call<AuthStatus>("GET", "/api/auth"),
  codexAuth: () => call<AuthStatus>("GET", "/api/auth/codex"),
  /** The other agents found on this machine, to pick as the reviewer by name. */
  agents: () => call<KnownAgent[]>("GET", "/api/agents"),
  /**
   * What an ACP agent lets you pick: asked of the agent, which is started for it. Named here, not
   * read from the saved prefs: Settings shows a pick before its save lands.
   */
  /**
   * The models Settings can pick from, asked of their source: a provider's own list on the key
   * saved for it (`anthropic`, `openai`, `compatible`) or the agent itself (`claude`, `codex`).
   * `error` is why it couldn't be asked, in words for the row.
   */
  models: (source: string) =>
    call<{ models?: { id: string; name: string }[]; error?: string }>(
      "GET",
      `/api/ai/models?${new URLSearchParams({ source })}`,
    ),
  agentChoices: (agent: string, command: string) =>
    call<AgentChoices>("GET", `/api/agents/choices?${new URLSearchParams({ agent, command })}`),
  saveCodexKey: (key: string | null) => call<{ hasKey: boolean }>("PUT", "/api/settings/codex-key", { key }),
  stopAgent: () => call<{ ok: true }>("POST", "/api/agent/stop", {}),
  undoAgent: () => call<{ restored: string[]; kept: string[] }>("POST", "/api/agent/undo", {}),
  agentChanges: async () => {
    const res = await fetch(`${base}/api/agent/changes`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.text();
  },
  /** What your coding agent changed for a comment's reply `at`. */
  replyChanges: async (id: string, at: number) => {
    const res = await fetch(`${base}/api/drafts/${id}/changes?${new URLSearchParams({ at: String(at) })}`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.text();
  },
  desk: () => call<Desk>("GET", "/api/desk"),
  answerAgent: (id: string, body: string) => call<Draft>("POST", `/api/drafts/${id}/reply`, { body }),
  search: (query: string, regex: boolean, caseSensitive: boolean, after?: string) =>
    ask<SearchResult>(
      `/api/search?${q({ q: query, regex: regex ? 1 : undefined, case: caseSensitive ? 1 : undefined, after })}`,
    ),
  /** The lines the change removed from the base that hold the text: the search can't find them on disk. */
  searchRemoved: (query: string) => ask<RemovedMatch[]>(`/api/search/removed?${q({ q: query })}`),
  saveTheme: (theme: unknown) => call<{ ok: true }>("PUT", "/api/settings", { theme }),
  /** The fields of the layout given; the server keeps the ones left out. */
  saveLayout: (layout: unknown) => call<{ ok: true }>("PUT", "/api/settings", { layout }),
  savePrefs: (prefs: Partial<Prefs>) => call<Prefs>("PUT", "/api/settings/prefs", prefs),
  saveClaudeKey: (key: string | null) => call<{ hasKey: boolean }>("PUT", "/api/settings/claude-key", { key }),
  /** Every setting of config.toml: its key, default, value, whether it's changed, and what's wrong. */
  configListing: () =>
    call<{ file: string; problems: ConfigProblem[]; entries: ConfigSetting[] }>("GET", "/api/config"),
  /** Sets one key in config.toml and answers with its entry; null takes the key out, so its default applies. */
  setConfig: (key: string, value: unknown) => call<ConfigSetting>("PUT", "/api/config", { key, value }),
  /** Opens config.toml in your editor, creating it when there is none. */
  openConfig: () => call<{ ok: true; file: string }>("POST", "/api/config/open", {}),
  /** The account at the GitHub host of `repo` (a review's id); outside a review, of your latest review's. */
  githubAccount: (repo?: string | null) =>
    call<GitHubAccount | null>("GET", `/api/settings/github?${q({ repo: repo ?? undefined })}`),
  saveGitHubToken: (token: string | null, repo?: string | null) =>
    call<GitHubAccount>("PUT", `/api/settings/github?${q({ repo: repo ?? undefined })}`, { token }),
  /** Your commands, and the ones in effect in `review`'s repository (yours alone without one). */
  commands: (review?: string | null) => request<CommandSettings>("GET", `${at(review)}/api/settings/commands`),
  saveCommands: (patch: Partial<Record<"checkout" | "editor", string | null>>, review?: string | null) =>
    request<CommandSettings>("PUT", `${at(review)}/api/settings/commands`, patch),
  openInEditor: (path: string, line: number) => call<{ ran: string }>("POST", "/api/open-in-editor", { path, line }),
  /** Shows a file or folder of the review in the system's file manager. */
  reveal: (path: string) => call<{ ok: true }>("POST", "/api/reveal", { path }),
  /** How AI runs now (`runs`), or null with `why` saying what is missing. */
  aiRuns: () => call<AiRuns>("GET", "/api/ai/runs"),
  compatibleKey: () => call<{ hasKey: boolean }>("GET", "/api/settings/compatible-key"),
  saveCompatibleKey: (key: string | null) => call<{ hasKey: boolean }>("PUT", "/api/settings/compatible-key", { key }),
  /** `have`: the patch the page has, by its fingerprint, which isn't sent again when it is still the one. */
  review: (hide: string[], have?: string) =>
    call<ReviewData>("GET", `/api/review?${q({ hide: hide.join(",") || undefined, have })}`),
  reviewSteps,
  /** The review's whole patch by its fingerprint, when it was too big to come with the file list. */
  reviewPatch: async (rev: string) => {
    const res = await fetch(`${base}/api/review/patch?${q({ rev })}`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.text();
  },
  /** The parts of that patch for the files at these places in its list. */
  reviewParts: (rev: string, at: number[]) =>
    ask<(string | null)[]>(`/api/review/parts?${q({ rev, at: at.join(",") })}`),
  file: (path: string, prev?: string) =>
    ask<FileContents>(`/api/file?${new URLSearchParams({ path, prev: prev ?? "" })}`),
  saveDraft: (d: Draft) => call<Draft>("PUT", "/api/drafts", d),
  deleteDraft: (id: string) => call("DELETE", `/api/drafts/${id}`, {}),
  applySuggestion: (id: string) => call("POST", `/api/drafts/${id}/apply`, {}),
  /** Writes one change's revert (or its undo) to the working tree. */
  revertChange: (path: string, r: Revert) => call("POST", "/api/revert", { path, ...r }),
  /** `rev`: the patch the page shows, which nit checks each file against before marking it. */
  setViewed: (paths: string[], viewed: boolean, rev: string) => call("POST", "/api/viewed", { paths, viewed, rev }),
  viewedText: (path: string) => ask<{ text: string | null }>(`/api/viewed-text?${q({ path })}`),

  github: (fresh = false) => ask<GitHubState>(`/api/github${fresh ? "?fresh=1" : ""}`),
  /**
   * Reopens the review on the code as it is now (`/api/refresh`). `behind` says why a pull
   * request's checkout is still behind it, when nit left it there (your own changes or commits).
   */
  refresh: () => call<{ ok: true; behind?: string | null }>("POST", "/api/refresh"),
  /** Another review in this one's folder: a branch, a commit or a pull request, as `nit <target>` there. */
  openOther: (target: string) => call<{ id: string }>("POST", "/api/open", { target }),
  bases: () => call<Bases>("GET", "/api/bases"),
  /** The review of this folder compared with another base: a branch or a commit. */
  changeBase: (base: string) => call<{ id: string }>("POST", "/api/base", { base }),
  /** Posts the drafts `ids` names, and no other the server may still hold. */
  /** `single`: one comment, posted at once with no verdict. */
  postReview: (event: ReviewEvent, summary: string, ids: string[], single = false) =>
    call<PostResult>("POST", "/api/github/review", { event, summary, ids, single }),
  resolveThread: (id: string, resolved: boolean) => call("POST", `/api/github/threads/${id}/resolve`, { resolved }),

  symbols: (path: string, prev?: string, includeOld = true) =>
    ask<{ new: Sym[] | null; old: Sym[] | null }>(`/api/symbols?${q({ path, prev, old: includeOld ? undefined : 0 })}`),
  files: (query: string) => ask<string[]>(`/api/files?${q({ q: query })}`),
  tokenDiff: (path: string) => ask<TokenDiff | null>(`/api/token-diff?${q({ path })}`),
  impact: (signal?: AbortSignal) => ask<Impact>("/api/impact", signal),
  /** How much the change asks of its reviewer (`server/rating.rs`). */
  rating: (signal?: AbortSignal) => ask<Rating>("/api/rating", signal),
  /** The errors the change introduces, by the language servers (`server/intel.rs`). */
  introduced: () => ask<Introduced>("/api/introduced"),
  merge: (signal?: AbortSignal) => ask<MergeCheck>("/api/merge", signal),
  conflicts: () => ask<Conflicts>("/api/conflicts"),
  conflictFile: (path: string) => ask<ConflictFile>(`/api/conflicts/file?${q({ path })}`),
  /** Writes a path's result, or takes a side or deletes it, and stages it. */
  resolveConflict: (body: { path: string; seen: string; text?: string; take?: "ours" | "theirs" | "delete" }) =>
    call<{ ok: true }>("POST", "/api/conflicts/resolve", body),
  /** Stages a file nit resolved as it is now: a generated one, made again. */
  stageConflict: (path: string) => call<{ ok: true }>("POST", "/api/conflicts/stage", { path }),
  /** Starts merging the review's base into its branch, stopped before the commit. */
  startMerge: () => call<{ ok: true }>("POST", "/api/conflicts/merge", {}),
  /** Ends the merge under way: the checkout back as it was before it. */
  abortMerge: () => call<{ ok: true }>("POST", "/api/conflicts/abort", {}),
  startOverConflict: (path: string) => call<{ ok: true }>("POST", "/api/conflicts/start-over", { path }),
  /** Says a file is generated in the repository's `.nit/config.toml`; answers with that file's path. */
  markGenerated: (path: string) => call<{ ok: true; file: string }>("POST", "/api/conflicts/generated", { path }),
  checkConflict: (path: string, text: string) => call<ConflictChecks>("POST", "/api/conflicts/check", { path, text }),
  identifiers: (at: At) => ask<{ name: string; col: number }[]>(`/api/identifiers?${q(at)}`),
  definition: (at: At, by: { name: string } | { col: number }) =>
    asked(
      ask<{ name: string | null; results: Location[]; source: "lsp" | "tree-sitter" | null }>(
        `/api/definition?${q({ ...at, ...by })}`,
      ),
    ),
  /** What only a language server answers: the type's definition, implementations, callers. */
  places: (kind: "type-definition" | "implementations" | "callers", at: At, col: number) =>
    asked(
      ask<{ results: Location[]; source: "lsp" | null; note?: string; loading?: boolean }>(
        `/api/${kind}?${q({ ...at, col })}`,
      ),
    ),
  outside: (id: number) => ask<OutsideSource>(`/api/outside?${q({ id })}`),
  /** A package's card from its registry (npm, crates.io, Go's proxy, PyPI); asked on ⌘-click only. */
  packageInfo: (eco: string, name: string, spec = "") => ask<PackageInfo>(`/api/package?${q({ eco, name, spec })}`),
  hover: (at: At, col: number) =>
    asked(
      ask<{ markdown: string | null; loading?: boolean; packages?: PackagesProblem | null }>(
        `/api/hover?${q({ ...at, col })}`,
      ),
    ),
  /** Installs the checkout's own packages (no install scripts) and restarts the TypeScript server. */
  installPackages: () => call<{ installed: boolean }>("POST", "/api/packages/install"),
  /** `at`: where the name was asked about, for a file only a language server reads. */
  references: (name: string, at: At & { col?: number }) =>
    asked(
      ask<{ name: string; changed: Location[]; untouched: Location[]; text: Location[]; truncated: boolean }>(
        `/api/references?${q({ name, ...at })}`,
      ),
    ),
  /** `all`: every server nit has, not only this repository's languages (Settings). */
  intelStatus: (path?: string, all?: boolean, review?: string | null) =>
    request<IntelStatus>("GET", `${at(review)}/api/intel/status?${q({ path, all: all ? 1 : undefined })}`),
  intelSwitch: (id: string, on: boolean, review?: string | null) =>
    request<{ enabled: string[] }>("POST", `${at(review)}/api/intel/switch`, { id, on }),
  /** Starts installing a server on this machine, with nit's own command for it; `intelStatus` says how it goes. */
  intelInstall: (id: string, review?: string | null) =>
    request<{ installing: boolean }>("POST", `${at(review)}/api/intel/install`, { id }),
};

/** A code-intelligence provider as `/api/intel/status` reports it. */
/** Why the checkout's packages make types poor, and the command that installs its own. */
export type PackagesProblem = { warning: string; install: string; installing: boolean };

export type IntelProvider = {
  id: string;
  name: string;
  program: string | null;
  source: "lsp" | "tree-sitter";
  languages: string[];
  /** `disabled`: installed, not turned on for this repository (reviews start in syntax mode). */
  state: "not-installed" | "installing" | "disabled" | "idle" | "starting" | "loading" | "ready" | "restarting" | "off";
  /** Turned on for this repository. */
  enabled: boolean;
  /** Off for the repository, and started by an agent's question for this review. */
  forAgent?: boolean;
  /** For a language this repository has, or the review touches, or turned on. */
  inUse?: boolean;
  version: string | null;
  /** Why it is off, or how to install one. */
  note: string | null;
  /** When none is installed, just the command that installs one, to run or copy. */
  install: string | null;
  /** When none is installed, why the last try at installing one failed. */
  installFailed?: string | null;
  /** What turning it on lets run (the branch's own build files), when anything beyond reading. */
  caution?: string | null;
  /** What about the checkout makes its answers poor (packages not installed), if anything. */
  warning?: string | null;
};
export type IntelStatus = {
  providers: IntelProvider[];
  /** Which provider answers for the file asked about. */
  file: { path: string; provider: string | null } | null;
};

/** Fired after a question that may have started a language server: the status line asks again. */
export const INTEL_ASKED = "nit:intel-asked";
function asked<T>(answer: Promise<T>): Promise<T> {
  void answer.finally(() => window.dispatchEvent(new Event(INTEL_ASKED))).catch(() => {});
  return answer;
}
