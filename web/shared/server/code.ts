// Written by `cargo test -p nit-code code_ts` from crates/nit-code/src: change the Rust, never this file.
import type { Side } from "./wire";

/**
 * What part of a declaration a change reached.
 */
export type ChangeKind = "signature" | "throws" | "returns" | "literal" | "body";

/**
 * What one changed file holds of the risks, so the file list can mark it.
 */
export type FileRisk = {
  path: string;
  /**
   * Places outside the change that its changed or removed declarations reach.
   */
  uses: number;
  /**
   * A migration dated before the base's newest.
   */
  backdated: boolean;
};

/**
 * What the change can break, as the page and the agent read it (`/api/impact`).
 */
export type Impact = {
  symbols: Array<ImpactSymbol>;
  uses: number;
  files: number;
  truncated: boolean;
  /**
   * False while a language server that will answer is still reading the project.
   */
  settled?: boolean;
  /**
   * Changed declarations nothing outside the change uses; only in the change's own answer.
   */
  quiet?: Array<QuietSymbol>;
  /**
   * Calls the change replaced in several places that lines it didn't touch still make.
   */
  oldForms?: Array<OldForm>;
};

/**
 * What reads one value a declaration's change altered.
 */
export type ImpactReaders = {
  what: string;
  uses: number;
  places: Array<Location>;
};

/**
 * One declaration the change touches that lines outside the change still use.
 */
export type ImpactSymbol = {
  path: string;
  name: string;
  kind: string;
  line: number;
  /**
   * It was there before the change and isn't now.
   */
  removed: boolean;
  /**
   * Uses on lines the change doesn't touch, and the files they are in.
   */
  uses: number;
  files: number;
  /**
   * Another declaration has this name: some of the uses may be its own.
   */
  ambiguous: boolean;
  /**
   * A language server found the uses, rather than their name.
   */
  exact: boolean;
  /**
   * A SQL declaration's uses: lines of SQL and string literals that name it.
   */
  byString: boolean;
  /**
   * What changed. A body change's uses aren't listed.
   */
  change: Array<ChangeKind>;
  /**
   * For a changed thrown value or string, what reads it: each value and its lines.
   */
  readers: Array<ImpactReaders>;
  places: Array<Location>;
};

/**
 * A place in the repo, for definitions and references.
 */
export type Location = {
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

/**
 * A moved block: its first and last line before, and after.
 */
export type Move = {
  old: [number, number];
  new: [number, number];
};

/**
 * A kind of noise the page can hide: a change a reader can skip.
 */
export type Noise = "layout" | "commas" | "imports";

/**
 * A call the change replaced in several places, that lines it didn't touch still make.
 */
export type OldForm = {
  old: string;
  new: string;
  replaced: number;
  left: number;
  places: Array<Location>;
};

/**
 * A changed declaration nothing outside the change uses.
 */
export type QuietSymbol = {
  path: string;
  name: string;
  kind: string;
  line: number;
  removed: boolean;
};

export type Rating = {
  level: RatingLevel;
  /**
   * About how long a careful read takes.
   */
  minutes: number;
  /**
   * Lines of code to read, and the files they are in.
   */
  read: number;
  files: number;
  /**
   * Every changed line, as git counts them.
   */
  total: number;
  /**
   * What is set aside or weighs less: lines in tests, docs, reformatted or moved code, and
   * generated files.
   */
  tests: number;
  docs: number;
  reformatted: number;
  generated: number;
  /**
   * The parts of the codebase the code to read is in, the most lines first.
   */
  areas: Array<string>;
  risks: Array<RatingRisk>;
  /**
   * Each file the risks are in, in the change's order. [`rate`] leaves it empty: the caller
   * that read the uses fills it. No default, so a rating kept from before it
   * existed is worked out again.
   */
  atRisk: Array<FileRisk>;
};

export type RatingLevel = "quick" | "light" | "medium" | "heavy";

/**
 * Something the change can break, with the place to look.
 */
export type RatingRisk =
  | {
    "kind": "callers";
    name: string;
    path: string;
    line: number;
    removed: boolean;
    uses: number;
    others: number;
  }
  | {
    "kind": "backdated";
    path: string;
    newest: string;
  }
  | {
    "kind": "found";
    said: string;
    path: string;
    line: number;
    side: Side;
    count: number;
  };

/**
 * One line matching a repo-wide search. Columns and ranges count UTF-16 units.
 */
export type SearchMatch = {
  path: string;
  line: number;
  text: string;
  /**
   * Up to two lines either side, for the excerpt the match is shown in.
   */
  before: Array<string>;
  after: Array<string>;
  ranges: Array<[number, number]>;
};

/**
 * `/api/search`'s answer: a page of the lines that match.
 */
export type SearchResult = {
  matches: Array<SearchMatch>;
  /**
   * More files are left to search; `next` is passed back for the next page.
   */
  truncated: boolean;
  next: string | null;
  /**
   * Set when a regex didn't compile and the literal text was searched for instead.
   */
  regexError?: string;
};

/**
 * A definition found by a grammar's tags query, as the outline lists it. Lines are 1-based.
 */
export type Symbol = {
  name: string;
  /**
   * function, method, class, interface, module, type, constant… (the query's capture name)
   */
  kind: string;
  line: number;
  startCol: number;
  endLine: number;
  endCol: number;
  nameLine: number;
  nameCol: number;
  /**
   * Whether the file exports it, where the language's syntax says (JavaScript, TypeScript,
   * Go, Rust, Java, C#). Unset elsewhere, and for tests and nested JS/TS symbols.
   */
  exported?: boolean;
};

/**
 * What changed inside a file's changed lines. `noise` has, per hunk, one entry per change: its
 * kind of noise, or null for a real change. `moves` are the blocks that moved within the file.
 */
export type TokenDiff = {
  additions: { [key in number]: Array<[number, number]> };
  deletions: { [key in number]: Array<[number, number]> };
  noise: Array<Array<Noise | null>>;
  moves: Array<Move>;
};
