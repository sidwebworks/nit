// Written by `cargo test -p nit nit_ts` from crates/nit/src: change the Rust, never this file.
import type { Impact, Rating } from "./code";
import type { Blame, Branch, Commit, CommitSize, ConfigProblem, ConflictChecks, ConflictOperation, ConflictSide, ConflictVersion, FileExperts, LineAuthors, LockfileChanges, Made, MergeConflict, PackagesProblem, Remade, StagedFile, Suggestions, UnmergedKind } from "./repo";
import type { AiRuns, FileCategory, FileContents, KeyProvider, ReviewData, Reviewer, ScannerSource, SecurityScan, Side } from "./wire";

/**
 * `GET /api/v1/about`: this nit, a newer release if one is out, and whether it starts at login.
 */
export type AboutNit = {
  version: string;
  install: InstallKind;
  latest: string | null;
  /**
   * nit is set to install updates itself (`updates.auto-install`).
   */
  auto: boolean;
  /**
   * False when `NIT_NO_UPDATE_CHECK=1` turned the hourly check off.
   */
  checks: boolean;
  /**
   * nit starts at login.
   */
  service: boolean;
  /**
   * This system can start nit at login: launchd, or a systemd that runs your services.
   */
  canStartAtLogin: boolean;
  /**
   * Starting at login is to be offered: you have reviewed something, and weren't asked.
   */
  offerLogin: boolean;
  /**
   * The nit answering: another one after an update means the page loads again.
   */
  build: string;
  update: UpdateStatus | null;
  /**
   * The version whose notes were last shown, when this nit's haven't been.
   */
  notesFrom: string | null;
};

/**
 * What an account runs: Claude Code or Codex on a login or key of its own, or nit's own
 * engine on an API key (`nit`), with nothing to install.
 */
export type AccountAgent = "claude" | "codex" | "nit";

/**
 * One login nit may run an agent under (`/settings/accounts`).
 */
export type AccountEntry = {
  name: string;
  agent: AccountAgent;
  /**
   * Whose API a `nit` account's key is for.
   */
  provider: KeyProvider;
  url: string;
  model: string;
  folder: string;
  signIn: SignIn;
  /**
   * Who it was set up for, when the agent says.
   */
  signedInAs: string | null;
};

/**
 * Something an agent lets a session choose between (ACP's session config options): its
 * model, how hard it thinks. Only lists are read; a switch nit never shows is left as it is.
 */
export type AgentChoice = {
  /**
   * The agent's id for it, which setting it names.
   */
  id: string;
  name: string;
  /**
   * What kind of choice it is, when the agent says: [`MODEL`], [`THOUGHT`].
   */
  category: string | null;
  /**
   * The value in use until another is set.
   */
  current: string;
  /**
   * What can be chosen, in the agent's order.
   */
  values: Array<AgentChoiceValue>;
};

export type AgentChoiceValue = {
  value: string;
  name: string;
};

/**
 * What the chosen agent offers (`/api/agents/choices`).
 */
export type AgentChoices = { choices: Array<AgentChoice> };

/**
 * The compatible providers Settings can prefill (`/api/ai/providers`).
 */
export type AiProviders = { providers: Array<ProviderPreset> };

export type AnsweredFile = {
  path: string;
  provider: string | null;
  /**
   * The language it is in, by its id in Settings → Languages: nit's (`typescript`),
   * or yours that serves it.
   */
  language: string | null;
};

/**
 * An agent's answer, or why it couldn't give one: the agent's state, not a failed request.
 */
export type Asked<T> =
  | T
  | { error: string };

/**
 * What a review can be compared with (`/api/bases`).
 */
export type Bases = {
  base: string;
  /**
   * Its own base, for a pull request opened by number.
   */
  pullRequest: string | null;
  default: string | null;
  /**
   * What this folder was compared with before, the latest first.
   */
  used: Array<string>;
  /**
   * Its branches and its remotes', the latest first, each with its last commit.
   */
  branches: Array<Branch>;
};

/**
 * `checks.run`: what the plugins' checks found in the changed files.
 */
export type CheckAnswer = { findings: Array<CheckFinding> };

/**
 * One finding a plugin check reports.
 */
export type CheckFinding = {
  /**
   * `<plugin>.<check>`.
   */
  check: string;
  path: string;
  line: number;
  message: string;
};

/**
 * What `languageServer.check` takes: a server you are writing, and the id it had when it is one
 * of yours being changed.
 */
export type Checked = {
  entry: { id: string; command: Array<string>; extensions: Record<string, string>; initializationOptions: string };
  was: string | null;
};

/**
 * `checks.run`: the changed files to check; all of them when not given.
 */
export type ChecksInput = { paths?: Array<string> };

export type ClaudeEffort = "default" | "low" | "medium" | "high" | "xhigh" | "max";

/**
 * What a page says.
 */
export type ClientFrame =
  | {
    "type": "subscribe";
    topic: string;
    after?: string;
  }
  | {
    "type": "unsubscribe";
    topic: string;
  }
  | {
    "type": "request";
    id: number;
    op: string;
    review?: string;
    input: unknown;
  }
  | {
    "type": "cancel";
    id: number;
  }
  | {
    "type": "presence";
    visible: boolean;
    focused: boolean;
  }
  | {
    "type": "writing";
    review: string;
    drafts: Array<string>;
  }
  | { "type": "ping" };

export type CodexEffort = "default" | "low" | "medium" | "high" | "xhigh";

/**
 * The identifier at a column of a line.
 */
export type ColumnInput = {
  col: number;
  path: string;
  side: Side;
  /**
   * 1-based.
   */
  line: number;
};

/**
 * One commit, its message and what it changed.
 */
export type CommitInfo = {
  commit: Commit;
  size: CommitSize;
};

/**
 * The commits the page lists, and whether they are the review's own.
 */
export type Commits = {
  /**
   * False when the review has none and these are the branch's latest.
   */
  own: boolean;
  commits: Array<Commit>;
};

/**
 * GET /api/config's body: config.toml's place, its problems and every setting.
 */
export type ConfigListing = {
  file: string;
  problems: Array<ConfigProblem>;
  entries: Array<ConfigSetting>;
};

/**
 * A setting as Settings lists it.
 */
export type ConfigSetting = {
  key: string;
  /**
   * The table it is in: `diff`, `ai`, `keys`.
   */
  group: string;
  type: ConfigValueType;
  /**
   * What an `enum` can be.
   */
  values?: Array<unknown>;
  minimum?: number;
  maximum?: number;
  maxLength?: number;
  default: unknown;
  doc: string;
  value: unknown;
  /**
   * The value differs from the default.
   */
  changed: boolean;
  from: ConfigSource;
  /**
   * What is wrong with the value written in the file.
   */
  error?: string;
};

/**
 * Where a setting's value comes from.
 */
export type ConfigSource = "user" | "default";

/**
 * The kind of value a setting takes, as Settings draws its control.
 */
export type ConfigValueType = "boolean" | "number" | "integer" | "string" | "enum" | "array";

/**
 * `conflict.check`: a result for an unmerged path, before it is written.
 */
export type ConflictCheckInput = {
  path: string;
  text: string;
};

/**
 * A run of a merged file: lines the merge settles, or lines each side changed its own way.
 */
export type ConflictChunk =
  | { same: string }
  | {
    base: string;
    ours: string;
    theirs: string;
    /**
     * Where the region starts (1-based) in the base, in ours and in theirs.
     */
    lines: [number, number, number];
    /**
     * What a rule resolves it to, when one applies: same, reformat, apart or entries.
     */
    rule: ConflictRule | null;
  };

/**
 * One unmerged path (`conflict.file`). `chunks` is null when a side is missing or binary.
 */
export type ConflictFile = {
  path: string;
  kind: UnmergedKind;
  chunks: Array<ConflictChunk> | null;
  /**
   * A tool writes this file: its chunks are null, and it takes a side whole.
   */
  generated: boolean;
  /**
   * Set when the file's own history says a tool writes it, though nothing calls it generated:
   * of its last `merges` merges that changed it on both sides, `novel` committed lines neither
   * side had. A guess, for the reader to confirm.
   */
  remade: Remade | null;
  /**
   * Without `chunks`, what each side has instead: ours, theirs.
   */
  versions: [ConflictVersion, ConflictVersion] | null;
  /**
   * The working file as read: sent back with a write, which is refused if it changed.
   */
  seen: string;
  /**
   * The last commit that changed the path on each side: ours, theirs.
   */
  last: [ConflictSide | null, ConflictSide | null];
};

/**
 * A path git left unmerged, or one nit resolved and can put back (`resolved`). `regions` is null
 * for a path with no text to merge. A `generated` file is one a tool writes: it is listed last
 * and never merged. `made` says where one stands after a side was taken: stale until the tool
 * makes it again, unstaged once it has, then done.
 */
export type ConflictPath = {
  path: string;
  /**
   * Null for a path nit resolved.
   */
  kind: UnmergedKind | null;
  regions: number | null;
  resolved: boolean;
  generated: boolean;
  made: Made | null;
};

export type ConflictRule = {
  name: string;
  text: string;
};

/**
 * What git stopped in, and the paths it left unmerged (`/api/conflicts`).
 */
export type Conflicts = {
  operation: ConflictOperation | null;
  files: Array<ConflictPath>;
};

/**
 * `code.definition`: a name on a line, or a column to read the identifier from (⌘-click on a
 * token).
 */
export type DefinitionInput = {
  name?: string;
  col?: number;
  path: string;
  side: Side;
  /**
   * 1-based.
   */
  line: number;
};

/**
 * Where a name is declared (`code.definition`). `name` is null when there was none to ask
 * about; `source` is null when nobody could read the file.
 */
export type Definitions = {
  name: string | null;
  results: Array<Place>;
  source: FoundBy | null;
  /**
   * Why there are none, when nit can tell: the name comes from a package the language
   * server can't see from this file.
   */
  note?: string;
};

/**
 * Community or Pro, and why.
 */
export type Edition =
  | { "edition": "pro" } & ProReason
  | { "edition": "community" } & Locked;

/**
 * A program `execute` ran, as nit keeps it for the reviewer to look back on.
 */
export type Executed = {
  program: string;
  calls: Array<ToolCall>;
  /**
   * From the start to the answer.
   */
  ms: number;
  /**
   * How many bytes of answer went back, when it ended well.
   */
  returned: number | null;
  /**
   * Why it failed, when it did.
   */
  failed: string | null;
};

/**
 * What CODEOWNERS says of a file: the file it was read from (null where the repository has
 * none), the rule that decides (null where none matches) and the owners it names (none: the file
 * is unowned).
 */
export type FileOwners = {
  file: string | null;
  rule: string | null;
  owners: Array<string>;
};

/**
 * Who knows one file of the review (`file.people`).
 */
export type FilePeople = {
  owners: FileOwners;
  experts: FileExperts;
};

/**
 * How large a file is on each side, in bytes; null on a side that doesn't have it.
 */
export type FileSizes = {
  old: number | null;
  new: number | null;
};

/**
 * `files.find`: files by a fuzzy name.
 */
export type FindInput = { q: string };

/**
 * The findings co-review learns about together: of one label and severity, in one kind of file.
 */
export type FindingGroup = {
  label: string;
  severity: string;
  fileKind: string;
};

/**
 * Who found a place: a language server, or nit's own reading.
 */
export type FoundBy = "lsp" | "tree-sitter";

/**
 * What is known of the identifier at a column (`code.hover`), as Markdown; null when there is
 * nothing to say.
 */
export type Hover = {
  markdown: string | null;
  source: FoundBy | null;
  /**
   * Whether a language server that could say is still reading the project; said when nit's
   * own reading answered after one was asked.
   */
  loading?: boolean;
  /**
   * What is wrong with the checkout's packages, said when a language server found something:
   * null when nothing is.
   */
  packages?: PackagesProblem | null;
  /**
   * Why the language server said nothing, when nit can tell (the name comes from a package
   * it can't see from this file): the card says it in place of the docs.
   */
  why?: string;
};

/**
 * How this nit was installed, which decides how it updates: Homebrew owns its copy, a release
 * from the install script replaces itself, and a build from source has no release to fetch.
 */
export type InstallKind = "brew" | "binary" | "source";

/**
 * A code-intelligence provider: a language server, or nit's own reading.
 */
export type IntelProvider = {
  id: string;
  name: string;
  program: string | null;
  source: IntelSource;
  languages: Array<string>;
  state: IntelState;
  /**
   * Turned on for this repository.
   */
  enabled: boolean;
  /**
   * Off for the repository, and started by an agent's question for this review.
   */
  forAgent: boolean;
  /**
   * For a language this repository has, or the review touches, or turned on.
   */
  inUse: boolean;
  version: string | null;
  /**
   * Why it is off, or how to install one.
   */
  note: string | null;
  /**
   * When none is installed, just the command that installs one, to run or copy.
   */
  install: string | null;
  /**
   * When none is installed, why the last try at installing one failed.
   */
  installFailed: string | null;
  /**
   * What turning it on lets run (the branch's own build files), when anything beyond reading.
   */
  caution: string | null;
  /**
   * What about the checkout makes its answers poor (packages not installed), if anything.
   */
  warning: string | null;
  /**
   * nit's own reading only: the files of each language it reads, by the language's name.
   */
  extensions?: { [key in string]: Array<string> };
};

export type IntelSource = "lsp" | "tree-sitter";

/**
 * A provider's state; `disabled` is a server installed and not turned on for the repository.
 */
export type IntelState = "not-installed" | "installing" | "disabled" | "idle" | "starting" | "loading" | "ready" | "restarting" | "off";

/**
 * `/api/intel/status`: what answers go to definition, references and hover.
 */
export type IntelStatus = {
  providers: Array<IntelProvider>;
  /**
   * Which provider answers for the file asked about.
   */
  file: AnsweredFile | null;
};

/**
 * The errors the change introduces, by the language servers (`change.introduced`).
 */
export type Introduced =
  | {
    errors: Array<IntroducedError>;
    /**
     * Errors in these files that are neither: not counted as the change's.
     */
    other: number;
    /**
     * Files the servers said nothing on in time: not clean, unknown.
     */
    unanswered: Array<string>;
    answered: number;
    /**
     * Servers loading, off, or that couldn't answer.
     */
    notes: Array<string>;
  }
  | {
    cantTell: string;
    /**
     * The reason alone in words ("Packages aren't installed here, …").
     */
    reason: string;
    /**
     * The command that installs the checkout's own.
     */
    install: string;
  }
  | {
    cantTell: string;
    reason: string;
    notes: Array<string>;
  };

/**
 * An error that is the change's, with the rule that says so.
 */
export type IntroducedError = { path: string, line: number, message: string, code: string | null, } & ({ "rule": "changed" } | { "rule": "use", name: string, });

export type JsonValue =
  | number
  | string
  | boolean
  | Array<JsonValue>
  | { [key in string]: JsonValue }
  | null;

/**
 * An activated key as the page shows it: its last four characters, never the key.
 */
export type KeyShown = {
  last4: string;
  product: string;
  plan: string;
};

/**
 * An agent that speaks ACP and is on this machine's PATH (`/api/agents`).
 */
export type KnownAgent = {
  /**
   * Its id in the ACP registry, and in config.toml (`ai.acp.agent`).
   */
  id: string;
  name: string;
  /**
   * What nit starts it with: `opencode acp`.
   */
  command: string;
};

/**
 * A server nit knows for a language.
 */
export type KnownServer = {
  id: string;
  name: string;
  /**
   * It is on this machine for this checkout, past nit's guards.
   */
  found: boolean;
  /**
   * How to get it, in words.
   */
  install: string;
};

/**
 * One language and the servers it has.
 */
export type Language = {
  /**
   * nit's id for it (`typescript`), or your server's for a language only yours serve.
   */
  id: string;
  name: string;
  kind: LanguageKind;
  /**
   * Its files' extensions, each with its LSP language id: what a server you add for it
   * starts with.
   */
  files: { [key in string]: string };
  /**
   * What nit reads of it without a server.
   */
  reads: Reads;
  /**
   * This repository has code in it, the review touches it, or its server is on.
   */
  inUse: boolean;
  /**
   * Where its server starts.
   */
  starts: Starts;
  /**
   * What nit picks for it, in words; none for a language only yours serve.
   */
  nitsChoice: string | null;
  /**
   * The server you chose: one of `servers`, or of yours. None is nit's choice.
   */
  chosen: string | null;
  /**
   * The servers nit knows for it.
   */
  servers: Array<KnownServer>;
  /**
   * The server that answers, as it stands for this repository; none when the one you chose
   * isn't there (`problem` says why).
   */
  answering: IntelProvider | null;
  problem: string | null;
  /**
   * Your servers that check its files beside the server.
   */
  linters: Array<Linter>;
};

/**
 * Where a language's server comes from.
 */
export type LanguageKind = "nit" | "yours" | "no-server";

/**
 * `GET /api/language-servers`: every language nit has a server for, then each of yours that
 * serves a language nit has none for, and all of your servers.
 */
export type LanguageServers = {
  languages: Array<Language>;
  yours: Array<YourServer>;
};

/**
 * A change to the language servers, saved in config.toml.
 */
export type LanguageServersSaved = { saved: boolean };

/**
 * `/api/launchpad`: the reviews nit remembers, and this nit's version.
 */
export type Launchpad = {
  reviews: Array<RecentReview>;
  version: string;
};

/**
 * What co-review has learned in a repository, for Settings to show and the co-review prompt
 * to carry.
 */
export type Learned = {
  /**
   * The groups of findings the reviewer dismissed, the ones co-review is told about first.
   */
  groups: Array<LearnedGroup>;
  /**
   * Exactly what the co-review prompt carries: empty when it is told nothing.
   */
  prompt: string;
  /**
   * How many proposals were dismissed, of those that count.
   */
  dismissed: number;
  /**
   * What became of the proposals of the last 30 days.
   */
  recent: RecentOutcomes;
};

/**
 * One thing a group's dismissed findings said, and how many of them said it.
 */
export type LearnedExample = {
  text: string;
  count: number;
};

/**
 * One group of findings the reviewer dismissed.
 */
export type LearnedGroup = {
  group: FindingGroup;
  /**
   * The group's kind, as the page names it: `Issues`, `Blocking issues`, `Structure comments`.
   */
  kind: string;
  /**
   * The group in a sentence: what it is, what became of it, and what it said.
   */
  text: string;
  /**
   * Up to three of what its dismissals said, with how many times each was said.
   */
  examples: Array<LearnedExample>;
  /**
   * Why co-review does not use this group yet; `None` when it is told about it.
   */
  next: string | null;
  /**
   * Whether co-review is told about it: it has the evidence it needs.
   */
  told: boolean;
  /**
   * Dismissed, other than as already handled; and of those, as wrong.
   */
  dismissed: number;
  wrong: number;
  /**
   * Accepted, as written or edited.
   */
  accepted: number;
};

/**
 * The licence as the page shows it (`/api/license`). The key itself never leaves nit.
 */
export type LicenseStatus = {
  edition: Edition;
  /**
   * The keychain hasn't answered yet (a system prompt is open): `edition` isn't known, ask
   * again.
   */
  keychainWaiting: boolean;
  /**
   * The key on this device.
   */
  key: KeyShown | null;
  device: string;
  /**
   * Where Buy goes.
   */
  buy: string;
};

/**
 * A name on a line, and the column it starts at.
 */
export type LineIdentifier = {
  name: string;
  col: number;
};

/**
 * A line of one side of a file of the review: where a code question is asked.
 */
export type LineInput = {
  path: string;
  side: Side;
  /**
   * 1-based.
   */
  line: number;
};

/**
 * One of your servers as a linter of a language.
 */
export type Linter = {
  id: string;
  /**
   * As it stands for this repository; none when it isn't there (`problem` says why).
   */
  server: IntelProvider | null;
  problem: string | null;
};

/**
 * What `review.load` takes: the kinds of change the reader hides (`whitespace`, and kinds of
 * noise), and the fingerprint of the patch the page has, which isn't sent again while it is
 * still the one.
 */
export type LoadInput = {
  hide?: Array<string>;
  have?: string;
};

/**
 * Why the AI features are locked: what the page and the command line say.
 */
export type Locked =
  | { "locked": "no-key" }
  | { "locked": "key-invalid" }
  | {
    "locked": "updates-ended";
    endedAt: number;
  }
  | {
    "locked": "offline";
    checkedAt: number;
  }
  | { "locked": "unchecked" }
  | { "locked": "clock-back" };

export type MapFile = {
  path: string;
  add: number;
  del: number;
  category: FileCategory | null;
  viewed: boolean;
};

/**
 * How the review's base stands against it (`change.merge`).
 */
export type MergeCheck = {
  base: string;
  /**
   * Commits the base has that the branch doesn't.
   */
  behind: number;
  /**
   * The files a merge would conflict in; null when git can't say.
   */
  conflicts: Array<MergeConflict> | null;
  /**
   * New lines that name what the base removed or changed; null when the base hasn't moved.
   */
  breaks: Impact | null;
};

export type Model = {
  id: string;
  name: string;
};

/**
 * The models a source offers (`/api/ai/models`).
 */
export type Models = {
  models: Array<Model>;
  /**
   * Set to `"models.dev"` when the catalog answered instead of the source's own list.
   */
  origin?: string;
};

/**
 * A request that takes nothing.
 */
export type NoInput = Record<symbol, never>;

/**
 * One operation's record, as the store keeps it and the page reads it.
 */
export type Operation = {
  /**
   * `op_` and a random id.
   */
  id: string;
  /**
   * What it does: `open-review` or `open-link`.
   */
  kind: string;
  state: OperationState;
  /**
   * Each step as it started and ended, in order.
   */
  steps: Array<{ start?: string; done?: string; detail?: string; ms?: number }>;
  /**
   * What it made, once it succeeded: `{ id }` for a review, `{ id, at }` for a link.
   */
  result: { id: string; at?: string } | null;
  /**
   * Why it failed, once it did.
   */
  problem: Problem | null;
  createdAt: number;
  updatedAt: number;
};

/**
 * Where an operation is.
 */
export type OperationState = "running" | "succeeded" | "failed";

/** What each request over `/api/v1/events` takes and answers, by its name. */
export type Ops = {
  "review.load": { input: LoadInput; output: ReviewData };
  "review.parts": { input: PartsInput; output: Array<string | null> };
  "file.read": { input: SidesInput; output: FileContents };
  "file.sizes": { input: SidesInput; output: FileSizes };
  "file.lockfile": { input: SidesInput; output: LockfileChanges | null };
  "file.viewedText": { input: PathInput; output: ViewedText };
  "file.symbols": { input: SymbolsInput; output: JsonValue };
  "file.tokenDiff": { input: PathInput; output: JsonValue };
  "file.blame": { input: PathInput; output: Blame };
  "file.owners": { input: PathInput; output: FileOwners };
  "file.people": { input: PathInput; output: FilePeople };
  "file.lineAuthors": { input: PathInput; output: LineAuthors };
  "files.all": { input: NoInput; output: Array<string> };
  "files.find": { input: FindInput; output: Array<string> };
  "commits.list": { input: NoInput; output: Commits };
  "commits.sizes": { input: NoInput; output: { [key in string]: CommitSize } };
  "commit.get": { input: ShaInput; output: CommitInfo };
  "commit.patch": { input: ShaInput; output: string };
  "people.suggested": { input: NoInput; output: Suggestions };
  "search.text": { input: SearchInput; output: JsonValue };
  "search.removed": { input: RemovedInput; output: Array<RemovedMatch> };
  "change.impact": { input: NoInput; output: JsonValue };
  "change.rating": { input: NoInput; output: Rating };
  "change.introduced": { input: NoInput; output: Introduced };
  "change.merge": { input: NoInput; output: MergeCheck };
  "conflict.staged": { input: PathInput; output: StagedFile };
  "conflict.file": { input: PathInput; output: ConflictFile };
  "conflict.check": { input: ConflictCheckInput; output: ConflictChecks };
  "code.identifiers": { input: LineInput; output: Array<LineIdentifier> };
  "code.definition": { input: DefinitionInput; output: Definitions };
  "code.typeDefinition": { input: ColumnInput; output: ServerPlaces };
  "code.implementations": { input: ColumnInput; output: ServerPlaces };
  "code.callers": { input: ColumnInput; output: ServerPlaces };
  "code.hover": { input: ColumnInput; output: Hover };
  "code.references": { input: ReferencesInput; output: References };
  "code.outside": { input: OutsideInput; output: OutsideSource };
  "package.info": { input: PackageInput; output: JsonValue };
  "checks.run": { input: ChecksInput; output: CheckAnswer };
  "languageServer.check": { input: Checked; output: ServerCheck };
};

/**
 * A place outside the review (a dependency, the standard library): read-only, known to the
 * server by `id` (`code.outside`), with its package and the server's hover at it.
 */
export type Outside = {
  id: number;
  package: string | null;
  version: string | null;
  hover: string | null;
};

/**
 * `code.outside`: an outside place by the id its definition answer gave.
 */
export type OutsideInput = { id: number };

/**
 * More of an outside place's file (`code.outside`).
 */
export type OutsideSource = {
  path: string;
  line: number;
  col: number;
  package: string | null;
  version: string | null;
  /**
   * The line `source` starts at.
   */
  start: number;
  /**
   * Null for a big or binary file.
   */
  source: string | null;
};

/**
 * `package.info`: a package by its ecosystem and name, and the version the code asks for.
 */
export type PackageInput = {
  eco: string;
  name: string;
  spec?: string;
};

/**
 * What `review.parts` takes: the patch the page was told of (`rev`), and the places in its list
 * of the files it wants.
 */
export type PartsInput = {
  rev: string;
  at: Array<number>;
};

/**
 * A file of the review, by its path in the checkout.
 */
export type PathInput = { path: string };

/**
 * A place in a definition, places or references answer, and who found it, so the page never
 * shows one list from two. One outside the review (a dependency, the standard library) has
 * `outside`.
 */
export type Place = {
  /**
   * Unsaid on the places of nit's own references.
   */
  source?: FoundBy;
  outside?: Outside;
  path: string;
  line: number;
  col: number;
  /**
   * The line's text, trimmed.
   */
  text: string;
  /**
   * The file is part of this review's diff.
   */
  inDiff: boolean;
  /**
   * The line itself was added or changed in this diff.
   */
  changed: boolean;
  kind?: string;
  /**
   * The definition's code (up to ~15 lines), when this is a definition.
   */
  snippet?: string;
  snippetStart?: number;
  /**
   * Set on a place only the base has: a declaration the change removed.
   */
  side?: Side;
  removed?: boolean;
};

export type PluginCommand = {
  /**
   * `linear.open`: the plugin's name, a dot, and the command's own.
   */
  id: string;
  title: string;
  keys: Array<string>;
  when: PluginWhen;
};

/**
 * What the page needs of a plugin to offer its commands.
 */
export type PluginInfo = {
  name: string;
  label: string;
  version: string;
  description: string;
  state: PluginState;
  /**
   * Why it's broken, or why nit turned it off.
   */
  error: string | null;
  /**
   * When nit turned it off for failing too often.
   */
  offAt: number | null;
  /**
   * Commands left out of its spec, and why.
   */
  problems: Array<string>;
  commands: Array<PluginCommand>;
  /**
   * The defaults each `nit.options { key = value }` declares, for editing in Settings.
   */
  options: Record<string, unknown>;
  /**
   * The values saved for its options in config.toml ([plugins.<name>.options]), filled by the
   * server; defaults stay in `options`.
   */
  values: Record<string, unknown>;
  /**
   * What the plugin adds: commands, checks, forges or scanners.
   */
  kinds: Array<PluginKind>;
  /**
   * Bundled with nit: it has no folder, and its scanner is turned on and off under Security.
   */
  core: boolean;
};

/**
 * A kind of thing a plugin adds, as Settings labels and filters its card with.
 */
export type PluginKind = "command" | "check" | "forge" | "scanner";

/**
 * `/plugins`: your plugins and their commands, then those bundled with nit.
 */
export type PluginList = { plugins: Array<PluginInfo> };

/**
 * `/api/plugins/{name}/log`: what a plugin wrote, the oldest first.
 */
export type PluginLog = { lines: Array<PluginLogLine> };

export type PluginLogLine = {
  at: number;
  /**
   * What the plugin said it is, of the levels the prelude's `ctx:log` takes.
   */
  level: "debug" | "info" | "warn" | "error";
  command: string | null;
  /**
   * The run that wrote it, and the trace that run is part of: the page's span for it.
   */
  run: string | null;
  trace: string | null;
  text: string;
};

export type PluginState = "on" | "off" | "disabled" | "broken";

/**
 * Where a command can run.
 */
export type PluginWhen = "review" | "global";

/**
 * Why nit is Pro.
 */
export type ProReason =
  | {
    "reason": "key";
    plan: string;
    product: string;
    /**
     * When Dodo last said the key is valid; Pro lasts 14 days past it without another.
     */
    checkedAt: number;
  }
  | {
    "reason": "kept";
    plan: string;
    product: string;
    /**
     * When Dodo last said the key was valid: the versions released until then are kept.
     */
    endedAt: number;
  }
  | { "reason": "local" };

/**
 * A refusal as it is sent: `application/problem+json`, over HTTP and in a WebSocket `problem`
 * frame alike.
 */
export type Problem = {
  /**
   * `urn:nit:problem:<code>`.
   */
  type: string;
  /**
   * The status's reason phrase.
   */
  title: string;
  status: number;
  /**
   * What went wrong, in words for the page to show.
   */
  detail: string;
  /**
   * What code reads: stable from one version to the next.
   */
  code: string;
  /**
   * The same request may succeed later, with the same `Idempotency-Key`.
   */
  isTransient: boolean;
  /**
   * The licence state, on a `402 locked`.
   */
  locked?: { locked: string };
  /**
   * GitHub refused because nit isn't signed in there.
   */
  signedOut?: boolean;
};

/**
 * Whose API nit's own engine calls. `auto`: the first one saved, in this order.
 */
export type Provider = "auto" | "anthropic" | "openai" | "compatible";

/**
 * A compatible provider preset from models.dev.
 */
export type ProviderPreset = {
  /**
   * Its id in models.dev.
   */
  id: string;
  /**
   * Its display name.
   */
  name: string;
  /**
   * Its OpenAI-compatible API base URL.
   */
  api: string;
  /**
   * The environment variables its SDK reads the key from.
   */
  env: Array<string>;
};

/**
 * How far you have read a review: its files, and the lines in the largest of them.
 */
export type ReadProgress = {
  files: number;
  viewed: number;
  lines: number;
  linesViewed: number;
};

/**
 * What nit reads of a language on its own, without a server.
 */
export type Reads = {
  /**
   * Its outline, definitions and references.
   */
  definitions: boolean;
  /**
   * A diff of its files by their syntax.
   */
  syntaxDiff: boolean;
};

/**
 * What became of a repository's proposals of late: taken as written, edited, or dismissed, and
 * of those, as wrong.
 */
export type RecentOutcomes = {
  accepted: number;
  edited: number;
  dismissed: number;
  wrong: number;
};

/**
 * A review nit remembers, as the Launchpad lists it.
 */
export type RecentReview = {
  id: string;
  repo: string | null;
  /**
   * The repository's page on its host, when nit knows where it is.
   */
  web: string | null;
  folder: string;
  root: string;
  /**
   * Your own clone of the repository; none when nit made the copy it reviews.
   */
  clone: string | null;
  branch: string;
  base: string;
  title: string | null;
  pr: number | null;
  /**
   * The clone to check its pull request out in again, when the folder it was in is gone.
   */
  reopen: string | null;
  drafts: number;
  open: boolean;
  running: RunningWork | null;
  openedAt: number;
  /**
   * Off the list until it opens again, or is brought back.
   */
  archived: boolean;
  /**
   * How much its change asked of a reviewer when nit last read it.
   */
  rating: Rating | null;
  /**
   * How far you have read it. None until it loads once.
   */
  progress: ReadProgress | null;
};

/**
 * Where a name is used (`code.references`): on lines the diff changed and lines it didn't, and
 * in `text` the matches in files nit has no grammar for.
 */
export type References = {
  name: string;
  changed: Array<Place>;
  untouched: Array<Place>;
  text: Array<Place>;
  truncated: boolean;
  source: FoundBy;
};

/**
 * `code.references`: a name, and where it was asked about, which a file only a language server
 * reads needs.
 */
export type ReferencesInput = {
  name: string;
  col?: number;
  path: string;
  side: Side;
  /**
   * 1-based.
   */
  line: number;
};

/**
 * `search.removed`: text or an expression, with capitals exact or with `case` always.
 */
export type RemovedInput = {
  q: string;
  regex?: boolean;
  case?: boolean;
};

/**
 * A line of the base the change removed: its file there, and its line there.
 */
export type RemovedMatch = {
  path: string;
  line: number;
  text: string;
  ranges: Array<[number, number]>;
};

/**
 * `[ai.acp]` overrides for a repository; each field is optional and over the same one in
 * `[ai.acp]`.
 */
export type RepoAcp = {
  /**
   * The agent by name, over `ai.acp.agent`.
   */
  agent: string | null;
  /**
   * The command that starts it, over `ai.acp.command`.
   */
  command: string | null;
  /**
   * Its model, over `ai.acp.model`.
   */
  model: string | null;
  /**
   * How hard it thinks, over `ai.acp.effort`.
   */
  effort: string | null;
};

/**
 * The `[ai]` choices one repository overrides, under `[repo."…".ai]`. Every field is an
 * override: a field left out uses the value in `[ai]`, and an override that sets nothing takes
 * part in no rule (see [`Config::ai_for`]).
 */
export type RepoAi = {
  /**
   * Which agent reviews, over `ai.reviewer`.
   */
  reviewer: Reviewer | null;
  /**
   * Claude Code's choices, over `[ai.claude]`.
   */
  claude: RepoClaude | null;
  /**
   * Codex's choices, over `[ai.codex]`.
   */
  codex: RepoCodex | null;
  /**
   * nit's own engine's choices, over `[ai.nit]`.
   */
  nit: RepoNit | null;
  /**
   * Another ACP agent's choices, over `[ai.acp]`.
   */
  acp: RepoAcp | null;
  /**
   * Which `[accounts]` entry reviews this repository, over `ai.reviewer`. Its agent is the
   * reviewer, and its folder is that agent's login.
   */
  account: string | null;
};

/**
 * One repository's AI override (`/settings/repo-ai`).
 */
export type RepoAiEntry = {
  key: string;
  ai: RepoAi;
};

/**
 * One review's repository and its effective AI (`/api/settings/repo`).
 */
export type RepoAiNow = {
  repo: string;
  origin: string | null;
  organization: string | null;
  folder: string | null;
  /**
   * What the narrowest saved scope sets over `[ai]` here.
   */
  ai: RepoAi;
  /**
   * What was picked for this review alone, over `ai`.
   */
  pick: RepoAi | null;
  effective: AiRuns;
};

/**
 * `[ai.claude]` overrides for a repository; each field is optional and over the same one in
 * `[ai.claude]`.
 */
export type RepoClaude = {
  /**
   * How Claude signs in, over `ai.claude.sign-in`.
   */
  "sign-in": SignIn | null;
  /**
   * The model, over `ai.claude.model`.
   */
  model: string | null;
  /**
   * How hard it thinks, over `ai.claude.effort`.
   */
  effort: ClaudeEffort | null;
};

/**
 * `[ai.codex]` overrides for a repository; each field is optional and over the same one in
 * `[ai.codex]`.
 */
export type RepoCodex = {
  /**
   * How Codex signs in, over `ai.codex.sign-in`.
   */
  "sign-in": SignIn | null;
  /**
   * The model, over `ai.codex.model`.
   */
  model: string | null;
  /**
   * How hard it thinks, over `ai.codex.effort`.
   */
  effort: CodexEffort | null;
};

/**
 * `[ai.nit]` overrides for a repository; each field is optional and over the same one in
 * `[ai.nit]`.
 */
export type RepoNit = {
  /**
   * Whose API nit's engine calls, over `ai.nit.provider`.
   */
  provider: Provider | null;
  /**
   * The model, over `ai.nit.model`.
   */
  model: string | null;
  /**
   * The model server's address, over `ai.nit.url`.
   */
  url: string | null;
  /**
   * How hard it thinks, over `ai.nit.effort`.
   */
  effort: ClaudeEffort | null;
};

/**
 * A change put back in the working tree: `expect` the lines from `start` as they are now, `put`
 * the base's in their place.
 */
export type Revert = {
  path: string;
  /**
   * The first line of `expect` in the working tree's file, from 1.
   */
  start: number;
  /**
   * The lines as the diff showed them, with the context around the change.
   */
  expect: Array<string>;
  /**
   * What goes in their place: the base's lines, with the same context.
   */
  put: Array<string>;
};

/**
 * `/api/launchpad/{id}/map`: the files of a review's change as it last loaded, the largest
 * first; `total` counts them all.
 */
export type ReviewMap = {
  files: Array<MapFile>;
  total: number;
};

/**
 * The AI work running in a review now: a co-review, a question, a reading guide, learning from
 * it, or applying comments.
 */
export type RunningWork = "review" | "ask" | "guide" | "learn" | "apply";

/**
 * `/api/security/scan`: the review's scan as it stands.
 */
export type ScanAnswer = { scan: SecurityScan | null };

/**
 * One scanner as Settings lists it.
 */
export type ScannerSetting = {
  id: string;
  name: string;
  source: ScannerSource;
  /**
   * What it looks for, in a few words.
   */
  about: string;
  /**
   * The config.toml key that turns it on and off; none for a plugin's, which its plugin turns
   * off.
   */
  key: string | null;
  on: boolean;
  /**
   * Found on your PATH; GitHub's always are.
   */
  installed: boolean;
  /**
   * The command that installs it, when nit knows one.
   */
  install: string | null;
  /**
   * Where its own install guide is.
   */
  link: string | null;
};

/**
 * `/api/security/scanners`: every scanner Settings lists, with whether it is on and installed.
 */
export type Scanners = { scanners: Array<ScannerSetting> };

/**
 * `search.text`: text or an expression in the folder; `after` is the cursor of the page before.
 */
export type SearchInput = {
  q: string;
  regex?: boolean;
  case?: boolean;
  after?: string;
};

/**
 * What nit says of a server you are adding or changing, before it is saved.
 */
export type ServerCheck = { problem: string | null };

/**
 * What the server says.
 */
export type ServerFrame =
  | {
    "type": "subscribed";
    topic: string;
    resumed: boolean;
  }
  | {
    "type": "event";
    topic: string;
    cursor: string;
    event: import("./wire").LiveEvent | { type: "operation"; operation: Operation };
  }
  | {
    "type": "ended";
    topic: string;
    problem?: Problem;
  }
  | {
    "type": "progress";
    id: number;
    step: { start?: string; done?: string; detail?: string; ms?: number };
  }
  | {
    "type": "result";
    id: number;
    output: unknown;
  }
  | {
    "type": "problem";
    id: number;
    problem: Problem;
  }
  | { "type": "pong" };

/**
 * What only a language server answers (`code.typeDefinition`, `code.implementations`,
 * `code.callers`): its places, or why there are none.
 */
export type ServerPlaces = {
  results: Array<Place>;
  source: FoundBy | null;
  note?: string;
  /**
   * The server is still reading the project.
   */
  loading?: boolean;
};

/**
 * A commit by its sha.
 */
export type ShaInput = { sha: string };

/**
 * A file's two sides: `path` in the working tree, `prev` at the base (`path` when not given).
 */
export type SidesInput = {
  path: string;
  prev?: string;
};

export type SignIn = "account" | "api-key";

/**
 * Where a language's server starts: in every repository, and in this one over that.
 */
export type Starts = {
  /**
   * In every repository that doesn't turn it off (`[languages.<id>] on`).
   */
  everywhere: boolean;
  /**
   * This repository's choice, over every repository's: on, off, or none.
   */
  here: boolean | null;
  /**
   * Why, on everywhere, it doesn't start in this repository on its own.
   */
  held: string | null;
};

/**
 * `file.symbols`: a file's declarations on both sides; `old: false` leaves out the base's.
 */
export type SymbolsInput = {
  old?: boolean;
  path: string;
  prev?: string;
};

/**
 * One tool call a program made.
 */
export type ToolCall = {
  tool: string;
  input: unknown;
  /**
   * How long it took, waiting its turn included.
   */
  ms: number;
  /**
   * Why it failed, when it did: the program was told by an error it could catch.
   */
  failed: string | null;
};

/**
 * A host that couldn't be asked, and why, in its words.
 */
export type Unanswered = {
  host: string;
  why: string;
};

/**
 * The one account of nit's own update, for every page of every review and the Launchpad: an
 * update under way (with its step and when it began), why the last one didn't happen, or that
 * this nit took over from an older one; none is `null`. A page reads it as it loads
 * (`/api/about`) and hears each step after; none keeps a state of its own.
 */
export type UpdateStatus =
  | {
    "state": "running";
    /**
     * The step `LiveEvent::UpdateProgress` says.
     */
    stage: "start" | "download" | "install" | "brew" | "brew-download" | "restart";
    done: number;
    total: number;
    since: number;
  }
  | {
    "state": "failed";
    reason: string;
    at: number;
  }
  | {
    "state": "updated";
    to: string;
    at: number;
  };

/**
 * A file's text when it was marked viewed: what changed since is shown against it.
 */
export type ViewedText = { text: string | null };

/**
 * `/api/launchpad/waiting`: the pull requests that wait for you, as the Launchpad lists them.
 */
export type Waiting = {
  pullRequests: Array<WaitingPullRequest>;
  /**
   * Those you reviewed that changed since.
   */
  changed: Array<WaitingPullRequest>;
  hosts: Array<string>;
  /**
   * The hosts you aren't signed in to.
   */
  signedOut: Array<string>;
  /**
   * The hosts that couldn't be asked: their pull requests are the ones last heard of.
   */
  failed: Array<Unanswered>;
};

/**
 * A pull request that waits for you, as the Launchpad lists it: GitHub's search and GraphQL name
 * the same facts differently.
 */
export type WaitingPullRequest = {
  /**
   * `owner/name`.
   */
  repo: string;
  number: number;
  title: string;
  url: string;
  author: string;
  updatedAt: string;
  draft: boolean;
  /**
   * What its author wrote.
   */
  body: string | null;
  /**
   * On one you reviewed that changed since: how you did, as GitHub names a review's state.
   */
  yourReview?: string;
  /**
   * A clone of its repository nit has reviewed in, where it can be opened: set by what knows
   * the reviews.
   */
  clone: string | null;
  /**
   * Its repository's page on its host: set by what knows the host.
   */
  web: string | null;
  /**
   * The review already open for it.
   */
  review: string | null;
};

/**
 * A server of yours, as config.toml has it, for the form.
 */
export type YourServer = {
  id: string;
  name: string;
  command: Array<string>;
  extensions: { [key in string]: string };
  /**
   * As JSON text, or empty.
   */
  initializationOptions: string;
  /**
   * Why nit can't run it as written.
   */
  problem: string | null;
};
