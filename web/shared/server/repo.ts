// Written by `cargo test -p nit-repo repo_ts` from crates/nit-repo/src: change the Rust, never this file.

/**
 * The commit that last changed each line of a file, as the checkout has it.
 */
export type Blame = {
  commits: Array<Blamed>;
  /**
   * For each line, its place in `commits`; none for a line that isn't committed.
   */
  lines: Array<number | null>;
};

export type Blamed = {
  sha: string;
  subject: string;
  author: string;
  /**
   * When it was made, in milliseconds.
   */
  at: number;
};

/**
 * A branch and the commit it ends in.
 */
export type Branch = {
  name: string;
  subject: string;
  /**
   * When that commit was made, in milliseconds.
   */
  at: number;
  /**
   * The branch checked out has all of it: there is nothing on it to review from here.
   */
  merged: boolean;
};

/**
 * A command: the value in your config file, and the one in effect here with where it's from.
 */
export type CommandSetting = {
  yours: string | null;
  effective: ConfiguredCommand | null;
};

/**
 * The commands as configured, for Settings: your config file, and each command in it.
 */
export type CommandSettings = {
  file: string;
  /**
   * The file parses: nit edits it in place, so only one that doesn't can't be written.
   */
  editable: boolean;
  checkout: CommandSetting;
  editor: CommandSetting;
  /**
   * The repository's own file, when Settings is about one.
   */
  repo: RepoFileState | null;
};

/**
 * One commit, as a list of them shows it.
 */
export type Commit = {
  sha: string;
  subject: string;
  author: string;
  email: string;
  /**
   * When it was made, in milliseconds.
   */
  at: number;
  /**
   * The commits it was made on: two or more for a merge.
   */
  parents: Array<string>;
  /**
   * The branches and tags that point at it.
   */
  refs: Array<CommitRef>;
  /**
   * What its message says after the subject.
   */
  body: string;
};

/**
 * A file a commit changed, under the name the commit left it with.
 */
export type CommitFile = {
  path: string;
  add: number;
  del: number;
};

/**
 * A branch or a tag, by the name people call it.
 */
export type CommitRef = {
  name: string;
  at: RefAt;
};

/**
 * What a commit changed: its files, and the lines added and removed in all; none for a merge.
 */
export type CommitSize = {
  add: number;
  del: number;
  files: Array<CommitFile>;
};

/**
 * Something wrong in the file: where, and what.
 */
export type ConfigProblem = {
  /**
   * The key, dotted; empty for the file as a whole.
   */
  key: string;
  line: number | null;
  message: string;
};

/**
 * A command and which layer set it, so nit can say where it came from.
 */
export type ConfiguredCommand = {
  run: string;
  from: string;
};

/**
 * What is wrong with a result, as code can tell.
 */
export type ConflictChecks = {
  /**
   * The first line that does not parse, when both sides did.
   */
  syntax: number | null;
  /**
   * Names the result declares more often in one scope than either side did.
   */
  duplicates: Array<string>;
};

/**
 * What git is in the middle of. In a rebase "ours" is the branch being rebuilt onto and
 * "theirs" the commit being replayed, so the page names the sides by these labels.
 */
export type ConflictOperation = {
  kind: OperationKind;
  ours: ConflictSide;
  theirs: ConflictSide;
};

/**
 * A commit, as a side of the operation or the last change to a file on it.
 */
export type ConflictSide = {
  /**
   * The branch, where git knows one; empty otherwise.
   */
  name: string;
  commit: string;
  author: string;
  subject: string;
};

/**
 * One side of a path taken whole, for the page to show what is chosen between.
 */
export type ConflictVersion = {
  /**
   * In bytes; `None` when the side doesn't have the file.
   */
  size: number | null;
  shown: Shown;
  /**
   * The side's change to the base; to an empty file where there is no base.
   */
  patch: string | null;
};

/**
 * Someone who knows a file: how many of the lines the review touches they wrote last, and how
 * many of its recent commits they made.
 */
export type Expert = {
  email: string;
  lines: number;
  commits: number;
  /**
   * Why they are listed, in a few words.
   */
  why: string;
  /**
   * They are you, or an author of the change.
   */
  role: Role | null;
  name: string;
  /**
   * Their GitHub login, with its `@`, where one of their emails says it.
   */
  handle: string | null;
};

/**
 * Who knows one file of the review.
 */
export type FileExperts = {
  people: Array<Expert>;
  /**
   * The lines blamed: those the review touches, at the base, up to [`MOST_LINES`].
   */
  lines: number;
  /**
   * The file's recent commits read.
   */
  commits: number;
  /**
   * For a file the base doesn't have: the folder whose commits were read instead.
   */
  folder: string | null;
  /**
   * More lines were touched than were blamed.
   */
  cut: boolean;
  /**
   * git took too long to answer, and what it did say is all there is.
   */
  slow: boolean;
};

/**
 * Someone who last changed a line of the file.
 */
export type LineAuthor = {
  /**
   * The email of the first of their commits read.
   */
  email: string;
  /**
   * They are you, or an author of the change.
   */
  role: Role | null;
  name: string;
  /**
   * Their GitHub login, with its `@`, where one of their emails says it.
   */
  handle: string | null;
};

/**
 * Who last changed each line of a file, read for the review that changes it.
 */
export type LineAuthors = {
  /**
   * Everyone who last changed a line here, on either side.
   */
  people: Array<LineAuthor>;
  commits: Array<LineCommit>;
  /**
   * The checkout's lines, as runs of lines one commit last changed.
   */
  new: Array<LineRun>;
  /**
   * The base's lines that the review removes, likewise.
   */
  old: Array<LineRun>;
  /**
   * More lines were removed than were read.
   */
  cut: boolean;
  /**
   * git took too long on a side: what it did say is all there is.
   */
  slow: boolean;
};

/**
 * A commit that last changed lines of the file.
 */
export type LineCommit = {
  sha: string;
  subject: string;
  /**
   * When its author made it, in milliseconds.
   */
  at: number;
  /**
   * Its author, in `people`.
   */
  person: number;
};

/**
 * Lines in a row that one commit last changed: `lines` of them from `line`. No commit: they
 * aren't committed yet.
 */
export type LineRun = {
  line: number;
  lines: number;
  commit: number | null;
};

/**
 * A package on one side only, at the versions it is pinned to.
 */
export type LockedPackage = {
  name: string;
  versions: Array<string>;
};

/**
 * A package on both sides at other versions: the ones it no longer has, and the ones it now has.
 */
export type LockedUpdate = {
  name: string;
  from: Array<string>;
  to: Array<string>;
};

/**
 * What a lockfile's change does to its packages.
 */
export type LockfileChanges = {
  added: Array<LockedPackage>;
  removed: Array<LockedPackage>;
  updated: Array<LockedUpdate>;
  /**
   * Packages on both sides at the same versions.
   */
  same: number;
};

/**
 * How far a generated file a side was taken of is from being made again.
 */
export type Made = "stale" | "unstaged" | "done";

/**
 * A file the merge would leave in conflict.
 */
export type MergeConflict = {
  path: string;
  /**
   * The regions git would mark in it; 0 for a conflict with no text to mark (deleted on one
   * side, a binary file).
   */
  regions: number;
};

/**
 * The git command that stopped, as `git <it> --continue` names it.
 */
export type OperationKind = "merge" | "rebase" | "cherry-pick" | "revert";

/**
 * Why a checkout's packages make types poor, and the command that installs its own.
 */
export type PackagesProblem = {
  warning: string;
  install: string;
  /**
   * An install is under way.
   */
  installing: boolean;
};

/**
 * Where a name is kept: a branch here, one on a remote, or a tag.
 */
export type RefAt = "here" | "remote" | "tag";

/**
 * How a file's past merges went, where both sides had changed it.
 */
export type Remade = {
  /**
   * The merges looked at: the last few that changed the file on both sides.
   */
  merges: number;
  /**
   * How many of them committed lines that neither side nor their base had.
   */
  novel: number;
};

/**
 * The repository's file as Settings shows it: where it is, whether git tracks it, and what is
 * wrong with it, each with what to do about it.
 */
export type RepoFileState = {
  /**
   * Its path, as it is typed; `None` when there is none, or nit reads neither of two.
   */
  file: string | null;
  tracked: boolean;
  problems: Array<ConfigProblem>;
};

/**
 * How a person stands to the review.
 */
export type Role = "you" | "author";

/**
 * What there is to show of a side taken whole.
 */
export type Shown = "lines" | "same" | "binary" | "big";

/**
 * The result of a path nit resolved.
 */
export type StagedFile = {
  /**
   * The result's blob; empty when the result deletes the path.
   */
  id: string;
  /**
   * What it changes on each side: ours, theirs.
   */
  versions: [ConflictVersion, ConflictVersion];
};

/**
 * One of the review's files, and what a suggested reviewer has to do with it.
 */
export type SuggestedFile = {
  path: string;
  /**
   * CODEOWNERS gives it to them.
   */
  owned: boolean;
  /**
   * When they last changed it, in milliseconds, in the commits read.
   */
  changed: number | null;
};

/**
 * A reviewer to ask, and why: a person, or a team CODEOWNERS names.
 */
export type SuggestedReviewer = {
  /**
   * Their name as git has it, or the owner as CODEOWNERS writes it.
   */
  name: string;
  handle: string | null;
  email: string | null;
  /**
   * A CODEOWNERS team (`@org/team`), not a person.
   */
  team: boolean;
  /**
   * Why, in a few words each.
   */
  why: Array<string>;
  /**
   * The review's files they own or changed lately, the latest changed first, then those they
   * only own; at most [`SUGGESTED_FILES`].
   */
  files: Array<SuggestedFile>;
};

/**
 * The reviewers to suggest for a review.
 */
export type Suggestions = {
  people: Array<SuggestedReviewer>;
  /**
   * Where the owners were read from; none without a CODEOWNERS file.
   */
  codeowners: string | null;
  /**
   * The review's files they were picked for.
   */
  files: number;
  /**
   * The commits read for who changed them lately.
   */
  commits: number;
  /**
   * git took too long to read the history: the owners alone decided.
   */
  slow: boolean;
};

/**
 * What happened to an unmerged path, as `git status` words it.
 */
export type UnmergedKind = "both-modified" | "both-added" | "deleted-by-them" | "deleted-by-us" | "added-by-us" | "added-by-them" | "both-deleted";
