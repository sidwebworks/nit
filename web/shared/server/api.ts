import { queryOptions } from "@tanstack/react-query";
import { Effect, Result, Schema } from "effect";
import { Emitter } from "../lib/event";
import { noop } from "../lib/lifecycle";
import type { LoadEvent } from "../lib/work";
import type { EditorThemeFile } from "../services/editor-themes";
import {
  AgentRunStarted,
  isUnreachable,
  JobStarted,
  LanguageServersSaved,
  type Locked,
  NeedsGitHub,
  PluginRunStarted,
  PostResult,
  Refused,
  refusalOf,
  rememberAsked,
  ScanAnswer,
  Unsure,
} from "./answers";
import type { Impact, Rating, SearchResult, Symbol as Sym, TokenDiff } from "./code";
import { events } from "./events";
import type { GitHubAccount, GitHubState, ReviewEvent } from "./github";
import type {
  AboutNit,
  AccountAgent,
  AccountEntry,
  AgentChoices,
  AiProviders,
  Asked,
  Bases,
  ConfigListing,
  ConfigSetting,
  ConflictFile,
  Conflicts,
  Definitions,
  FileOwners,
  FilePeople,
  FindingGroup,
  Hover,
  IntelStatus,
  Introduced,
  KnownAgent,
  LanguageServers,
  Launchpad,
  Learned,
  LicenseStatus,
  MergeCheck,
  Models,
  Operation,
  Ops,
  OutsideSource,
  PluginList,
  PluginLog,
  References,
  RemovedMatch,
  RepoAi,
  RepoAiEntry,
  RepoAiNow,
  ReviewMap,
  Scanners,
  ServerCheck,
  ServerPlaces,
  SignIn,
  Waiting,
} from "./nit";
import type {
  Blame,
  CommandSettings,
  Commit,
  CommitSize,
  ConflictChecks,
  LineAuthors,
  LockfileChanges,
  StagedFile,
  Suggestions,
} from "./repo";
import type { Desk, Revert } from "./types";
import type {
  AgentRun,
  AiRuns,
  AskThread,
  AuthStatus,
  Draft,
  FileContents,
  Job,
  KeyProvider,
  Lens,
  Prefs,
  ReviewData,
  Side,
} from "./wire";

/**
 * The review this page is for, as its address: `/r/<id>`. Empty on the Launchpad and Settings.
 * Only for the page's own links: nit's API is at `/api/v1`.
 */
export const base = location.pathname.match(/^\/r\/[^/]+/)?.[0] ?? "";

/** This page's review, by its id; null on the Launchpad and Settings. */
export const pageReview = base ? base.slice("/r/".length) : null;

const V1 = "/api/v1";

/** A review's resources. */
const reviewAt = (id: string) => `${V1}/reviews/${encodeURIComponent(id)}`;

/**
 * Where to ask what one repository decides: a review of it, by id; this page's review by default;
 * nit's own settings where there is neither.
 */
const at = (review?: string | null) => {
  const id = review || pageReview;
  return id ? reviewAt(id) : V1;
};

/** This page's review's resources (`/api/v1/reviews/{id}`), for what the page shows by address: an image. */
export const reviewApi = at();

const unreachable = new Emitter<void>();
/** A request found no server to answer it. */
export const onDidNotReach = unreachable.event;

type Method = "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";

/** Every request but a read or a delete has a JSON body, `{}` when it says nothing more. */
const hasBody = (method: Method) => method !== "GET" && method !== "HEAD" && method !== "DELETE";

async function send(
  method: Method,
  url: string,
  body?: unknown,
  options: { signal?: AbortSignal; headers?: Record<string, string> } = {},
): Promise<Response> {
  const isSent = hasBody(method);
  return fetch(url, {
    method,
    ...(options.signal ? { signal: options.signal } : {}),
    headers: { ...(isSent ? { "content-type": "application/json" } : {}), ...options.headers },
    ...(isSent ? { body: JSON.stringify(body ?? {}) } : {}),
  }).catch((error: unknown) => {
    rememberAsked(error, said(method, url));
    if (isUnreachable(error)) unreachable.fire();
    throw error;
  });
}

/** A request as an error names it: which one, not which review it was about nor what it asked. */
const said = (method: string, url: string) =>
  `${method} ${(url.split("?")[0] ?? url).replace(/^\/api\/v1\/reviews\/[^/]+/, "/api/v1/reviews/*")}`;

/** What an answer holds, or its refusal thrown. An empty answer (204) is `{}`. */
async function request<T>(
  method: Method,
  url: string,
  body?: unknown,
  options?: { signal?: AbortSignal; headers?: Record<string, string> },
): Promise<T> {
  const res = await send(method, url, body, options);
  const told = await res.json().catch(() => ({}));
  if (res.ok) return told as T;
  throw refusalOf(res.status, told, said(method, url));
}

/** A request whose answer is text; a refusal is read as any other's. */
async function textOf(url: string): Promise<string> {
  const res = await send("GET", url);
  if (res.ok) return res.text();
  throw refusalOf(res.status, await res.json().catch(() => ({})), said("GET", url));
}

/** How AI asked for didn't start: locked in Community, refused, or no answer to say. */
export type NotStarted = Locked | Refused | Unsure;

/** How many times a change marked with an idempotency key is sent again, after the first. */
export const MAX_RETRIES = 3;
const FIRST_BACKOFF_MS = 250;
const MAX_BACKOFF_MS = 4000;

/**
 * How long to wait before the retry after `retries` earlier ones: what the server's `Retry-After`
 * says (seconds), or a wait that doubles each time up to a cap, at a random point in its upper half
 * so pages that failed together don't retry together.
 */
export function backoffMs(retries: number, retryAfter: string | null, random = Math.random()) {
  const seconds = retryAfter === null ? Number.NaN : Number(retryAfter);
  if (Number.isFinite(seconds) && seconds >= 0) return seconds * 1000;
  const ceiling = Math.min(MAX_BACKOFF_MS, FIRST_BACKOFF_MS * 2 ** retries);
  return ceiling / 2 + (random * ceiling) / 2;
}

type Change = {
  method: Exclude<Method, "GET" | "HEAD">;
  url: string;
  body?: unknown;
  /**
   * The route takes an `Idempotency-Key`: one is made for this change, and a lost answer or a
   * transient refusal is sent again with it, at most `MAX_RETRIES` times. The server runs it once.
   */
  isKeyed?: boolean;
};

/**
 * Sends a change, with every way it can fail in its type: refused (not done), or no answer nit can
 * read (perhaps done). A keyed change is retried with its key before it is given up.
 */
const sendChange = Effect.fnUntraced(function* <A>(
  { method, url, body, isKeyed = false }: Change,
  answer: Schema.ConstraintDecoder<A>,
): Effect.fn.Return<A, NotStarted> {
  const asked = said(method, url);
  const unsure = (cause: unknown) => new Unsure({ asked, cause });
  const headers: Record<string, string> = isKeyed ? { "idempotency-key": crypto.randomUUID() } : {};
  for (let retries = 0; ; retries++) {
    const mayRetry = isKeyed && retries < MAX_RETRIES;
    const sent = yield* Effect.result(
      Effect.tryPromise({ try: (signal) => send(method, url, body, { signal, headers }), catch: unsure }),
    );
    if (Result.isFailure(sent)) {
      if (!mayRetry) return yield* Effect.fail(sent.failure);
      yield* Effect.sleep(backoffMs(retries, null));
      continue;
    }
    const res = sent.success;
    if (res.ok) {
      const told = yield* Effect.tryPromise({ try: () => res.json() as Promise<unknown>, catch: unsure });
      return yield* Schema.decodeUnknownEffect(answer)(told).pipe(Effect.mapError(unsure));
    }
    const refusal = refusalOf(res.status, yield* Effect.promise(() => res.json().catch(() => null)), asked);
    if (!(mayRetry && refusal instanceof Refused && refusal.isTransient)) return yield* Effect.fail(refusal);
    yield* Effect.sleep(backoffMs(retries, res.headers.get("retry-after")));
  }
});

/** The same for what Community has too, where locked is a refusal like any other. */
const unlocked = <A>(sent: Effect.Effect<A, NotStarted>, asked: string): Effect.Effect<A, Refused | Unsure> =>
  sent.pipe(Effect.catchTag("Locked", (e) => Effect.fail(new Refused(e.message, asked, 402))));

/**
 * A change that must not be made twice, as an Effect: its type says how it can fail, and whoever
 * runs it has to tell a refusal (not done) from no answer (perhaps done).
 */
const change = <A>(sending: Change, answer: Schema.ConstraintDecoder<A>): Effect.Effect<A, Refused | Unsure> =>
  unlocked(sendChange(sending, answer), said(sending.method, sending.url));

/** Starts AI on this page's review, keyed. */
const start = <A>(path: string, body: unknown, answer: Schema.ConstraintDecoder<A>) =>
  sendChange({ method: "POST", url: at() + path, body, isKeyed: true }, answer);

/**
 * A keyed change for a caller that awaits it. Retried as `sendChange` does; no answer throws what
 * the last try failed with (a `TypeError` when nit was gone), a refusal throws it.
 */
async function keyed<T>(url: string, body?: unknown): Promise<T> {
  const done = await Effect.runPromise(
    Effect.result(sendChange({ method: "POST", url, body, isKeyed: true }, Schema.Unknown)),
  );
  if (Result.isSuccess(done)) return done.success as T;
  const { failure } = done;
  throw failure._tag === "Unsure" && failure.cause instanceof Error ? failure.cause : failure;
}

/** A keyed change that starts an operation (`202 { operation }`), followed to its end on its topic. */
async function operated<T>(url: string, body: unknown, onStep: (e: LoadEvent) => void): Promise<T> {
  const { operation } = await keyed<{ operation: Operation }>(url, body);
  return (await events.follow(operation, onStep, said("POST", url))) as T;
}

/**
 * A question about this page's review, asked as a typed request on the page's connection, so a slow
 * one holds up no other. `signal` drops it, on the server too.
 */
const ask = <K extends keyof Ops>(op: K, input: Ops[K]["input"], signal?: AbortSignal) =>
  events.request(op, input, { review: pageReview, ...(signal ? { signal } : {}) });

/** A server of yours as the form writes it (`conf/languages.rs`'s `Entry`). */
export type ServerEntry = {
  id: string;
  command: string[];
  extensions: Record<string, string>;
  /** JSON text, or empty. */
  initializationOptions: string;
};

/** Saving a server: what it was called, and the language it is added for, as its server or a linter. */
export type ServerSaving = {
  entry: ServerEntry;
  was: string | null;
  language: string | null;
  role: "server" | "linter" | null;
};

/** A package as `package.info` describes it. */
export type PackageInfo = {
  eco: string;
  name: string;
  latest: string | null;
  description: string | null;
  license: string | null;
  deprecated: string | null;
  links: { label: string; url: string }[];
};

/**
 * `/api/v1/notifications`: the system this nit runs on, and whether it shows nit's notifications:
 * `allowed`, `not-asked` (it asks the first time), `denied` (turned off for nit in the system's
 * settings), or `unavailable` (nothing to show them: an open tab stands in).
 */
export type NotificationStatus = { os: string; reach: "allowed" | "not-asked" | "denied" | "unavailable" };

/**
 * `/api/v1/services-menu`: whether nit's Mac app offers Open in nit in every app's Services menu
 * (never elsewhere), the menu item's `title`, its `shortcut` as menus show it (`⌃⌥⌘O`; null for
 * none) and the one nit `suggested`.
 */
export type ServicesMenu =
  | { offered: false }
  | { offered: true; title: string; shortcut: string | null; suggested: string };

const q = (params: Record<string, string | number | undefined>) =>
  new URLSearchParams(
    Object.entries(params)
      .filter(([, v]) => v !== undefined)
      .map(([k, v]) => [k, String(v)]),
  );

/** `?fresh=1`: an answer that isn't kept, asked now. */
const fresh = (isFresh: boolean) => (isFresh ? "?fresh=1" : "");

const named = encodeURIComponent;

export type At = { path: string; side: Side; line: number };

/** What only a language server answers, by the operation that asks it. */
const PLACES = {
  "type-definition": "code.typeDefinition",
  implementations: "code.implementations",
  callers: "code.callers",
} as const;

/** A span of the page's Effect code, as it ended. */
export type FinishedSpan = {
  name: string;
  traceId: string;
  spanId: string;
  parentSpanId: string | null;
  durationMs: number;
  /** Why it failed, when it did. */
  failure: string | null;
  attributes: Record<string, unknown>;
};

export const api = {
  /** `check` has nit ask Dodo about the key now, not at its next daily check. */
  license: (check = false) => request<LicenseStatus>("GET", `${V1}/license${fresh(check)}`),
  /** Updates nit and restarts its server, as `nit update` does; false when one is already under way. */
  update: () => keyed<{ started: boolean }>(`${V1}/updates`),
  /** Whether this device's system shows nit's notifications (`daemon/notify.rs`). */
  notifications: () => request<NotificationStatus>("GET", `${V1}/notifications`),
  /** Asks the system whether nit may notify: on a Mac, macOS asks you, once. */
  askNotifications: () => request<NotificationStatus>("POST", `${V1}/notifications/ask`),
  /** Shows a notification now, whatever the switches say. */
  testNotification: () => request<NotificationStatus & { shown: boolean }>("POST", `${V1}/notifications/test`),
  /** Opens the system's settings for nit's notifications (a Mac's System Settings). */
  openSystemNotifications: () => request<{ ok: true }>("POST", `${V1}/notifications/system`),
  /** Open in nit, in every app's Services menu on a Mac (`daemon/services_menu.rs`). */
  servicesMenu: () => request<ServicesMenu>("GET", `${V1}/services-menu`),
  /** Gives Open in nit nit's shortcut; refused when another service has it, by that one's name. */
  setServicesShortcut: () => request<ServicesMenu>("PUT", `${V1}/services-menu/shortcut`),
  /** Opens System Settings at the keyboard's shortcuts, where Open in nit's is changed. */
  openShortcutSettings: () => request<{ ok: true }>("POST", `${V1}/services-menu/system`),
  /** `check` has nit ask GitHub for a newer release now, not at its next hourly look. */
  about: (check = false) => request<AboutNit>("GET", `${V1}/about${fresh(check)}`),
  /** The last lines nit's server logged. */
  log: () => request<{ lines: string }>("GET", `${V1}/log`),
  /** `CHANGES.md` as `version` has it: this nit's when null, else a newer release's. */
  changes: (version: string | null) =>
    request<{ version: string; text: string }>("GET", version ? `${V1}/changes/${named(version)}` : `${V1}/changes`),
  /** Says this nit's notes were shown, so no other page shows them again. */
  notesSeen: () => request<unknown>("PUT", `${V1}/changes/seen`),
  /** Asks nit to update itself; how it goes arrives on the page's connection. */
  startUpdate: () => change({ method: "POST", url: `${V1}/updates`, isKeyed: true }, Schema.Unknown),
  setLoginService: (on: boolean) => request<{ service: boolean }>("PUT", `${V1}/login-service`, { on }),
  /** "No" to the offer to start at login: it isn't made again. */
  declineLogin: () => request<unknown>("PUT", `${V1}/login-service/declined`),
  activateLicense: (key: string) => request<LicenseStatus>("PUT", `${V1}/license`, { key }),
  deactivateLicense: () => request<LicenseStatus>("DELETE", `${V1}/license`),
  /** The settings and theme the server puts in a page before first paint, as it would now (`boot_script`). */
  bootScript: () => textOf(`${V1}/boot.js`),
  launchpad: () => request<Launchpad>("GET", `${V1}/launchpad`),
  reviewMap: (id: string) => request<ReviewMap | null>("GET", `${V1}/launchpad/${named(id)}/map`),
  /** Reads a review's change again from its folder; `read` is false when that is gone, or on another branch now. */
  readReview: (id: string) => request<{ read: boolean }>("POST", `${V1}/launchpad/${named(id)}/read`),
  archiveReview: (id: string, archived: boolean) =>
    request<{ ok: true }>("PUT", `${V1}/launchpad/${named(id)}/archived`, { archived }),
  /** Asked of nit itself, so a review's page can ask too. `fresh`: GitHub is asked now, for no kept answer. */
  waiting: (isFresh = false) => request<Waiting>("GET", `${V1}/launchpad/waiting${fresh(isFresh)}`),
  /** Opens a review of a pull request or branch in a clone: an operation, its steps told as they come. */
  openReview: (clone: string, target: string, onStep: (e: LoadEvent) => void = noop) =>
    operated<{ id: string }>(`${V1}/opens`, { clone, target }, onStep),
  /** Has a pull request's commits fetched before you open it. */
  openAhead: (clone: string, target: string) => request("POST", `${V1}/opens/ahead`, { clone, target }),
  /** Opens the review a link to a page of a repository names (`/github.com/acme/shop/blob/main/x.ts#L3`). */
  openLink: (link: string, onStep: (e: LoadEvent) => void) =>
    operated<{ id: string; at: string }>(`${V1}/link-opens`, { link }, onStep),
  agent: () => request<{ run: AgentRun | null }>("GET", `${at()}/agent`),
  applyAgent: (ids?: string[]) => start("/agent/apply", { ids }, AgentRunStarted),
  coreview: (lens: Lens = "general", scope: "new" | "all" = "new") => start("/coreview", { lens, scope }, JobStarted),
  guide: () => start("/guide", {}, JobStarted),
  learn: () =>
    start("/learn", {}, JobStarted).pipe(
      Effect.catchTag("Refused", (e) => Effect.fail(e.signedOut ? new NeedsGitHub() : e)),
    ),
  ask: (b: { path: string; side: Side; start: number; end: number; question: string; followUp?: string | null }) =>
    start("/ask", b, JobStarted),
  job: () => request<{ job: Job | null }>("GET", `${at()}/agent/job`),
  /** What co-review has learned from what you did with its proposals in this repository. */
  learned: (review?: string | null) => request<Learned>("GET", `${at(review)}/learned`),
  /** Forgets what co-review learned: the dismissals of one group of findings, or everything. */
  forgetLearned: (review?: string | null, group: FindingGroup | null = null) =>
    request<{ ok: true }>("DELETE", group ? `${at(review)}/learned/dismissals?${q(group)}` : `${at(review)}/learned`),
  asks: () => request<AskThread[]>("GET", `${at()}/asks`),
  deleteAsk: (id: string) => request<{ ok: true }>("DELETE", `${at()}/asks/${named(id)}`),
  auth: () => request<AuthStatus>("GET", `${at()}/auth`),
  codexAuth: () => request<AuthStatus>("GET", `${at()}/auth/codex`),
  /** The other agents found on this machine, to pick as the reviewer by name. */
  agents: () => request<KnownAgent[]>("GET", `${at()}/agents`),
  /**
   * The models Settings can pick from, asked of their source: a provider's own list on the key
   * saved for it (`anthropic`, `openai`, `compatible`) or the agent itself (`claude`, `codex`),
   * falling back to the models.dev catalog when the source can't answer or no key is saved.
   * `origin` is `models.dev` when the list came from that catalog. `error` is why it couldn't be
   * asked, in words for the row.
   */
  models: (source: string, account?: string) =>
    request<Asked<Models>>("GET", `${at()}/ai/models?${q({ source, account })}`),
  /**
   * The server presets Settings can pick from, from the models.dev catalog. `error` is why the
   * catalog couldn't be read, in words for the row.
   */
  providers: () => request<Asked<AiProviders>>("GET", `${at()}/ai/providers`),
  /**
   * What an ACP agent lets you pick: asked of the agent, which is started for it. Named here, not
   * read from the saved prefs: Settings shows a pick before its save lands.
   */
  agentChoices: (agent: string, command: string) =>
    request<Asked<AgentChoices>>("GET", `${at()}/agents/choices?${q({ agent, command })}`),
  saveCodexKey: (key: string | null) => request<{ hasKey: boolean }>("PUT", `${at()}/settings/codex-key`, { key }),
  stopAgent: () => request<{ ok: true }>("POST", `${at()}/agent/stop`),
  undoAgent: () => keyed<{ restored: string[]; kept: string[] }>(`${at()}/agent/undo`),
  agentChanges: () => textOf(`${at()}/agent/changes`),
  /** What your coding agent changed for a comment's reply `at`. */
  replyChanges: (id: string, at_: number) => textOf(`${at()}/drafts/${named(id)}/changes?${q({ at: at_ })}`),
  desk: () => request<Desk>("GET", `${at()}/desk`),
  answerAgent: (id: string, body: string) => keyed<Draft>(`${at()}/drafts/${named(id)}/replies`, { body }),
  search: (query: string, regex: boolean, caseSensitive: boolean, after?: string, signal?: AbortSignal) =>
    ask(
      "search.text",
      { q: query, regex, case: caseSensitive, ...(after !== undefined ? { after } : {}) },
      signal,
    ) as Promise<SearchResult>,
  /** The lines the change removed from the base that hold the text: the search can't find them on disk. */
  searchRemoved: (query: string, regex = false, caseSensitive = false, signal?: AbortSignal) =>
    ask("search.removed", { q: query, regex, case: caseSensitive }, signal) as Promise<RemovedMatch[]>,
  saveTheme: (theme: unknown) => request<{ ok: true }>("PUT", `${at()}/settings/theme`, { theme }),
  /** The fields of the layout given; the server keeps the ones left out. */
  saveLayout: (layout: unknown) => request<{ ok: true }>("PATCH", `${at()}/settings/layout`, layout),
  savePrefs: (prefs: Partial<Prefs>) => request<Prefs>("PATCH", `${at()}/settings/prefs`, prefs),
  saveClaudeKey: (key: string | null) => request<{ hasKey: boolean }>("PUT", `${at()}/settings/claude-key`, { key }),
  /** Every setting of config.toml: its key, default, value, whether it's changed, and what's wrong. */
  configListing: () => request<ConfigListing>("GET", `${at()}/config`),
  /** Sets one key in config.toml and answers with its entry; null takes the key out, so its default applies. */
  setConfig: (key: string, value: unknown) =>
    request<ConfigSetting>("PUT", `${at()}/config/${named(key)}`, { value: value ?? null }),
  /** Opens config.toml in your editor, creating it when there is none. */
  openConfig: () => request<{ ok: true; file: string }>("POST", `${at()}/config/open`),
  /** The account at the GitHub host of `repo` (a review's id); outside a review, of your latest review's. */
  githubAccount: (repo?: string | null) =>
    request<GitHubAccount | null>("GET", `${at()}/settings/github?${q({ repo: repo ?? undefined })}`),
  saveGitHubToken: (token: string | null, repo?: string | null) =>
    request<GitHubAccount>("PUT", `${at()}/settings/github?${q({ repo: repo ?? undefined })}`, { token }),
  /** Your commands, and the ones in effect in `review`'s repository (yours alone without one). */
  commands: (review?: string | null) => request<CommandSettings>("GET", `${at(review)}/settings/commands`),
  saveCommands: (patch: Partial<Record<"checkout" | "editor", string | null>>, review?: string | null) =>
    request<CommandSettings>("PATCH", `${at(review)}/settings/commands`, patch),
  openInEditor: (path: string, line: number) =>
    request<{ ran: string }>("POST", `${at()}/open-in-editor`, { path, line }),
  /** Shows a file or folder of the review in the system's file manager. */
  reveal: (path: string) => request<{ ok: true }>("POST", `${at()}/reveal`, { path }),
  /** How AI runs now (`runs`), or null with `why` saying what is missing. */
  aiRuns: () => request<AiRuns>("GET", `${at()}/ai/runs`),
  /** Every `[repo."…".ai]` override that sets something, under Settings → AI → Per repository. */
  repoAiList: () => request<{ repos: RepoAiEntry[] }>("GET", `${at()}/settings/repo-ai`),
  /** Writes one repository's override (empty `ai` removes it); answers with the list, as `repoAiList`. */
  saveRepoAi: (key: string, ai: RepoAi) =>
    request<{ repos: RepoAiEntry[] }>("PUT", `${at()}/settings/repo-ai`, { key, ai }),
  /** The logins nit may run an agent under, for the Accounts list in AI & MCP. */
  accounts: () => request<{ accounts: AccountEntry[] }>("GET", `${at()}/settings/accounts`),
  /** Writes one account (null removes it), with its API key when it signs in with one; answers as `accounts`. */
  saveAccount: (
    name: string,
    account: {
      agent: AccountAgent;
      provider?: KeyProvider;
      url?: string;
      model?: string;
      folder?: string;
      "sign-in"?: SignIn;
      "signed-in-as"?: string;
    } | null,
    key?: string,
  ) => request<{ accounts: AccountEntry[] }>("PUT", `${at()}/settings/accounts`, { name, account, key }),
  /** Whether an account's login folder is signed in, and as whom. */
  accountStatus: (name: string) =>
    request<AuthStatus>("GET", `${at()}/settings/accounts/${encodeURIComponent(name)}/status`),
  /**
   * Signs an account in through the agent's own login, in the browser, then writes it; answers as
   * `accounts` once that is done. Aborted, the login is stopped.
   */
  signInAccount: (name: string, account: { agent: AccountAgent; folder: string }, signal: AbortSignal) =>
    request<{ accounts: AccountEntry[] }>(
      "POST",
      `${at()}/settings/accounts/${encodeURIComponent(name)}/sign-in`,
      account,
      { signal },
    ),
  /** The open review's repository and its effective AI (`GET /settings/repo`), for a review only. */
  repoNow: (review?: string | null) => request<RepoAiNow>("GET", `${at(review)}/settings/repo`),
  /** What runs AI in this review alone; an override that sets nothing goes back to its scope's primary. */
  pickAi: (ai: RepoAi) => request<RepoAiNow>("PUT", `${at()}/settings/repo`, { ai }),
  compatibleKey: () => request<{ hasKey: boolean }>("GET", `${at()}/settings/compatible-key`),
  saveCompatibleKey: (key: string | null) =>
    request<{ hasKey: boolean }>("PUT", `${at()}/settings/compatible-key`, { key }),
  /**
   * The review, as its list of files and its patch. `have`: the patch the page has, by its
   * fingerprint, which isn't sent again when it is still the one. `onStep` hears each step of
   * the load as the server takes it.
   */
  review: (hide: string[], have?: string, onStep?: (e: LoadEvent) => void) =>
    events.request(
      "review.load",
      { hide, ...(have !== undefined ? { have } : {}) },
      { review: pageReview, ...(onStep ? { onProgress: onStep } : {}) },
    ) as Promise<ReviewData>,
  /** The parts of the review's patch, by its fingerprint, for the files at these places in its list: a patch too big to come with the list comes a few files at a time. */
  reviewParts: (rev: string, at_: number[]) => ask("review.parts", { rev, at: at_ }) as Promise<(string | null)[]>,
  file: (path: string, prev?: string, signal?: AbortSignal) =>
    ask("file.read", { path, ...(prev !== undefined ? { prev } : {}) }, signal) as Promise<FileContents>,
  saveDraft: (d: Draft) => request<Draft>("PUT", `${at()}/drafts/${named(d.id)}`, d),
  deleteDraft: (id: string) => request("DELETE", `${at()}/drafts/${named(id)}`),
  applySuggestion: (id: string) => keyed(`${at()}/drafts/${named(id)}/apply`),
  /** Writes one change's revert (or its undo) to the working tree. */
  revertChange: (path: string, r: Revert) => keyed(`${at()}/reverts`, { path, ...r }),
  /** `rev`: the patch the page shows, which nit checks each file against before marking it. */
  setViewed: (paths: string[], viewed: boolean, rev: string) =>
    request("PUT", `${at()}/viewed`, { paths, viewed }, { headers: { "if-match": `"${rev}"` } }),
  /** The colours of a theme your editor has installed. */
  editorTheme: (name: string) => request<EditorThemeFile>("GET", `${V1}/editor-theme?${q({ name })}`),
  viewedText: (path: string) => ask("file.viewedText", { path }) as Promise<{ text: string | null }>,

  github: (isFresh = false) => request<GitHubState>("GET", `${at()}/github${fresh(isFresh)}`),
  /**
   * Reopens the review on the code as it is now. `behind` says why a pull request's checkout is
   * still behind it, when nit left it there (your own changes or commits).
   */
  refresh: () => keyed<{ ok: true; behind?: string | null }>(`${at()}/refresh`),
  /** Another review in this one's folder: a branch, a commit or a pull request, as `nit <target>` there. */
  openOther: (target: string) => keyed<{ id: string }>(`${at()}/opens`, { target }),
  bases: () => request<Bases>("GET", `${at()}/bases`),
  /** The review of this folder compared with another base: a branch or a commit. */
  changeBase: (base_: string) => keyed<{ id: string }>(`${at()}/bases`, { base: base_ }),
  /**
   * Posts the drafts `ids` names, and no other the server may still hold. `single`: one comment,
   * posted at once with no verdict.
   */
  postReview: (event: ReviewEvent, summary: string, ids: string[], single = false) =>
    change(
      { method: "POST", url: `${at()}/github/reviews`, body: { event, summary, ids, single }, isKeyed: true },
      PostResult,
    ),
  resolveThread: (id: string, resolved: boolean) =>
    request("PUT", `${at()}/github/threads/${named(id)}/resolved`, { resolved }),

  /** Your plugins and their commands. Every review has them; Settings on its own page asks through the one it shows. */
  plugins: (review?: string | null) => request<PluginList>("GET", `${at(review)}/plugins`),
  /**
   * Starts a plugin's command: the run at once, how it goes on the page's connection. `traceparent`
   * (W3C) is the page's span for it: the run, and every line it logs, join that trace.
   */
  runPlugin: (command: string, traceparent?: string) =>
    change(
      { method: "POST", url: `${at()}/plugins/runs`, body: { command, traceparent }, isKeyed: true },
      PluginRunStarted,
    ),
  /** The page's spans as they end: `nit --debug` prints them. Says whether it's watching. */
  reportSpans: (spans: FinishedSpan[]) => request<{ debug: boolean }>("POST", `${at()}/plugins/spans`, { spans }),
  pluginLog: (name: string, review?: string | null) =>
    request<PluginLog>("GET", `${at(review)}/plugins/${named(name)}/log`),
  /**
   * The review's security scan, started when its patch has none kept; `again` scans even so, and
   * `download` lets Trivy download its database first. It settles on the page's connection.
   */
  scanSecurity: (again: boolean, download = false) =>
    change({ method: "POST", url: `${at()}/security/scans`, body: { again, download }, isKeyed: true }, ScanAnswer),
  /** Every security scanner Settings lists, on and installed or not. */
  securityScanners: (review: string | null) => request<Scanners>("GET", `${at(review)}/security/scanners`),
  /** Turns a plugin that failed too often back on. */
  turnPluginOn: (name: string, review?: string | null) =>
    request<{ on: boolean }>("PUT", `${at(review)}/plugins/${named(name)}/on`),
  /** Shows the plugins folder in your file manager, made first when there's none. */
  openPluginsFolder: (review?: string | null) => request<{ ok: true }>("POST", `${at(review)}/plugins/folder`),
  /** Shows a plugin's folder in your file manager. */
  openPluginFolder: (name: string, review?: string | null) =>
    request<{ ok: true }>("POST", `${at(review)}/plugins/${named(name)}/folder`),
  /** Opens a plugin's plugin.lua in your editor, at its error's line when it can't be read. */
  openPluginSource: (name: string, review?: string | null) =>
    request<{ ok: true }>("POST", `${at(review)}/plugins/${named(name)}/source`),

  symbols: (path: string, prev?: string, includeOld = true, signal?: AbortSignal) =>
    ask("file.symbols", { path, ...(prev !== undefined ? { prev } : {}), old: includeOld }, signal) as Promise<{
      new: Sym[] | null;
      old: Sym[] | null;
    }>,
  /** How large a file is on each side, in bytes; null where it isn't. */
  fileSizes: (path: string, prev?: string, signal?: AbortSignal) =>
    ask("file.sizes", { path, ...(prev !== undefined ? { prev } : {}) }, signal) as Promise<{
      old: number | null;
      new: number | null;
    }>,
  lockfile: (path: string, prev?: string, signal?: AbortSignal) =>
    ask("file.lockfile", { path, ...(prev !== undefined ? { prev } : {}) }, signal) as Promise<LockfileChanges | null>,
  /** Every file git tracks here. */
  allFiles: () => ask("files.all", {}) as Promise<string[]>,
  /** `own`: the review's commits; false when it has none and these are the branch's latest. */
  commits: () => ask("commits.list", {}) as Promise<{ own: boolean; commits: Commit[] }>,
  commitSizes: () => ask("commits.sizes", {}) as Promise<Record<string, CommitSize>>,
  commitPatch: (sha: string, signal?: AbortSignal) => ask("commit.patch", { sha }, signal) as Promise<string>,
  /** One commit, its message and what it changed; a commit never changes. */
  commit: (sha: string, signal?: AbortSignal) =>
    ask("commit.get", { sha }, signal) as Promise<{ commit: Commit; size: CommitSize }>,
  blame: (path: string, signal?: AbortSignal) => ask("file.blame", { path }, signal) as Promise<Blame>,
  /** A file's owners, from the repository's CODEOWNERS file: no history is read. */
  owners: (path: string, signal?: AbortSignal) => ask("file.owners", { path }, signal) as Promise<FileOwners>,
  /** Who knows a file: its owners, and who changed the lines the review touches and keeps the file. */
  filePeople: (path: string, signal?: AbortSignal) => ask("file.people", { path }, signal) as Promise<FilePeople>,
  /** The reviewers nit suggests, and why. */
  suggestions: (signal?: AbortSignal) => ask("people.suggested", {}, signal) as Promise<Suggestions>,
  /** Who last changed each line of a file of the review, on both sides. */
  lineAuthors: (path: string, signal?: AbortSignal) =>
    ask("file.lineAuthors", { path }, signal) as Promise<LineAuthors>,
  files: (query: string) => ask("files.find", { q: query }) as Promise<string[]>,
  tokenDiff: (path: string, signal?: AbortSignal) =>
    ask("file.tokenDiff", { path }, signal) as Promise<TokenDiff | null>,
  impact: (signal?: AbortSignal) => ask("change.impact", {}, signal) as Promise<Impact>,
  /** How much the change asks of its reviewer (`server/rating.rs`). */
  rating: (signal?: AbortSignal) => ask("change.rating", {}, signal) as Promise<Rating>,
  /** The errors the change introduces, by the language servers (`server/intel.rs`). */
  introduced: () => ask("change.introduced", {}) as Promise<Introduced>,
  merge: (signal?: AbortSignal) => ask("change.merge", {}, signal) as Promise<MergeCheck>,
  conflicts: () => request<Conflicts>("GET", `${at()}/conflicts`),
  stagedFile: (path: string, signal?: AbortSignal) => ask("conflict.staged", { path }, signal) as Promise<StagedFile>,
  conflictFile: (path: string, signal?: AbortSignal) => ask("conflict.file", { path }, signal) as Promise<ConflictFile>,
  /** Writes a path's result, or takes a side or deletes it, and stages it. */
  resolveConflict: (body: { path: string; seen: string; text?: string; take?: "ours" | "theirs" | "delete" }) =>
    keyed<{ ok: true }>(`${at()}/conflicts/resolve`, body),
  /** Stages a file nit resolved as it is now: a generated one, made again. */
  stageConflict: (path: string) => keyed<{ ok: true }>(`${at()}/conflicts/stage`, { path }),
  /** Starts merging the review's base into its branch, stopped before the commit. */
  startMerge: () => keyed<{ ok: true }>(`${at()}/conflicts/merge`),
  /** Ends the merge under way: the checkout back as it was before it. */
  abortMerge: () => keyed<{ ok: true }>(`${at()}/conflicts/abort`),
  startOverConflict: (path: string) => keyed<{ ok: true }>(`${at()}/conflicts/start-over`, { path }),
  /** Says a file is generated in the repository's `.nit/config.toml`; answers with that file's path. */
  markGenerated: (path: string) => keyed<{ ok: true; file: string }>(`${at()}/conflicts/generated`, { path }),
  checkConflict: (path: string, text: string) => ask("conflict.check", { path, text }) as Promise<ConflictChecks>,
  // What a lookup asks: `signal` drops the question on the server too.
  identifiers: (place: At, signal?: AbortSignal) =>
    ask("code.identifiers", place, signal) as Promise<{ name: string; col: number }[]>,
  definition: (place: At, by: { name: string } | { col: number }, signal?: AbortSignal) =>
    asked(ask("code.definition", { ...place, ...by }, signal) as Promise<Definitions>),
  /** What only a language server answers: the type's definition, implementations, callers. */
  places: (kind: keyof typeof PLACES, place: At, col: number, signal?: AbortSignal) =>
    asked(ask(PLACES[kind], { ...place, col }, signal) as Promise<ServerPlaces>),
  outside: (id: number) => ask("code.outside", { id }) as Promise<OutsideSource>,
  /** A package's card from its registry (npm, crates.io, Go's proxy, PyPI); asked on ⌘-click only. */
  packageInfo: (eco: string, name: string, spec = "") =>
    ask("package.info", { eco, name, ...(spec ? { spec } : {}) }) as Promise<PackageInfo>,
  hover: (place: At, col: number, signal?: AbortSignal) =>
    asked(ask("code.hover", { ...place, col }, signal) as Promise<Hover>),
  /** Installs the checkout's own packages (no install scripts) and restarts the TypeScript server. */
  installPackages: () => keyed<{ installed: boolean }>(`${at()}/packages/install`),
  /** `place`: where the name was asked about, for a file only a language server reads. */
  references: (name: string, place: At & { col?: number }, signal?: AbortSignal) =>
    asked(ask("code.references", { name, ...place }, signal) as Promise<References>),
  /** `all`: every server nit has, not only this repository's languages (Settings). */
  intelStatus: (path?: string, all?: boolean, review?: string | null) =>
    request<IntelStatus>("GET", `${at(review)}/intel/status?${q({ path, all: all ? 1 : undefined })}`),
  /** On or off for `review`'s repository; null puts it back to its language's default. */
  intelSwitch: (id: string, on: boolean | null, review?: string | null) =>
    request<{ enabled: string[] }>("PUT", `${at(review)}/intel/servers/${named(id)}/enabled`, { on }),
  /** Starts installing a server on this machine, with nit's own command for it; `intelStatus` says how it goes. */
  intelInstall: (id: string, review?: string | null) =>
    request<{ installing: boolean }>("POST", `${at(review)}/intel/servers/${named(id)}/install`),
  /** Each language's server and linters, and your own servers; as `review`'s repository has them, or with none. */
  languageServers: (review: string | null) => request<LanguageServers>("GET", `${at(review)}/language-servers`),
  /** What nit says of a server you are writing, before it is saved: nothing is written. */
  checkServer: (entry: ServerEntry, was: string | null, review: string | null) =>
    events.request("languageServer.check", { entry, was }, { review: review ?? pageReview }) as Promise<ServerCheck>,
  /** The server that answers for `language`; null puts back nit's choice. */
  chooseServer: (language: string, server: string | null, review: string | null) =>
    change(
      { method: "PUT", url: `${at(review)}/language-servers/languages/${named(language)}/server`, body: { server } },
      LanguageServersSaved,
    ),
  /** Your server written whole (renamed from `was`), and chosen for `language` or added as its linter. */
  saveServer: ({ entry, was, language, role }: ServerSaving, review: string | null) =>
    change(
      {
        method: "PUT",
        url: `${at(review)}/language-servers/servers/${named(entry.id)}`,
        body: { entry, was, language, role },
      },
      LanguageServersSaved,
    ),
  /** Your server gone, and every place that named it. */
  removeServer: (id: string, review: string | null) =>
    change({ method: "DELETE", url: `${at(review)}/language-servers/servers/${named(id)}` }, LanguageServersSaved),
  /** `language`'s server starts in every repository that doesn't turn it off, or only where one turns it on. */
  startEverywhere: (language: string, on: boolean, review: string | null) =>
    change(
      { method: "PUT", url: `${at(review)}/language-servers/languages/${named(language)}/default`, body: { on } },
      LanguageServersSaved,
    ),
  /** One of yours checks `language`'s files beside its server, or stops. */
  lintWith: (language: string, id: string, on: boolean, review: string | null) =>
    change(
      {
        method: "PUT",
        url: `${at(review)}/language-servers/languages/${named(language)}/linters/${named(id)}`,
        body: { on },
      },
      LanguageServersSaved,
    ),
};

const intelAsked = new Emitter<void>();
/** Fires after a question that may have started a language server: the status line asks again. */
export const onDidAskIntel = intelAsked.event;
function asked<T>(answer: Promise<T>): Promise<T> {
  void answer.finally(() => intelAsked.fire()).catch(noop);
  return answer;
}

// What nit's pages and the menu bar's panel both ask. Here and not in `query.ts`, whose other queries
// bring the review's state with them: the panel is kept open for days, and loads none of it.

/** The reviews nit remembers, and its version. */
export const remembered = queryOptions({ queryKey: ["launchpad"], queryFn: api.launchpad });

/** The pull requests that ask for your review. The server keeps GitHub's answer for half a minute. */
export const waitingForYou = queryOptions({
  queryKey: ["waiting"],
  queryFn: () => api.waiting(),
  staleTime: 30_000,
  refetchInterval: 60_000,
});

/** Which edition nit is can't be read yet: your system is asking whether nit may read its keychain. */
export class KeychainWaits extends Error {
  constructor() {
    super("Answer your system's keychain prompt first.");
    this.name = "KeychainWaits";
  }
}

/** The licence, once it is known; `check` has nit ask Dodo about the key now. */
export async function readLicense(check = false) {
  const license = await api.license(check);
  if (license.keychainWaiting) throw new KeychainWaits();
  return license;
}

/** Community or Pro. The server decides, so an answer serves for a while; a key changed here is put in (`LicenseSettings.tsx`). */
export const licenseQuery = queryOptions({
  queryKey: ["license"],
  queryFn: () => readLicense(),
  staleTime: 60_000,
  retry: false,
});
