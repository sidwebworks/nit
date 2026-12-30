import { draftTallyAt } from "~/modules/comments/drafts";
import { stats } from "~/modules/review/lines";
import type { Rating } from "~/shared/server/code";
import type { FileCategory } from "~/shared/server/wire";
import type { State } from "~/shared/state/state";
import { readyGitHub } from "~/shared/state/state";

/** What a file asks of a reader: its code, or one of the kinds that ask less. */
export type Kind = "read" | "tests" | "docs" | "reformatted" | "generated";
const KIND: Record<FileCategory, Kind> = {
  test: "tests",
  docs: "docs",
  formatting: "reformatted",
  generated: "generated",
};

export type ChangedFile = {
  path: string;
  add: number;
  del: number;
  kind: Kind;
  viewed: boolean;
  /** Places outside the change that use what it changed. */
  uses: number;
  /** Of what it changed, how much no test uses. */
  untested: number;
  /** A migration dated before the base's newest. */
  isBackdated: boolean;
  isAtRisk: boolean;
  /** Lines a CI check flagged. */
  flagged: number;
  /** Open threads and your drafts. */
  comments: number;
};
/** Folders that hold packages: the part of the codebase is the folder in them. */
const HOLDERS = new Set(["apps", "crates", "libs", "modules", "packages", "services"]);

export function areaOf(path: string) {
  const [first, second, ...rest] = path.split("/");
  if (first === undefined || second === undefined) return "Top folder";
  return HOLDERS.has(first) && rest.length ? second : first;
}

/** `category` as the server gives it: none is code to read. */
export const kindOf = (category: FileCategory | null | undefined): Kind => (category ? KIND[category] : "read");

/** What a review's rating says of a file. */
export function riskOf(rating: Rating | null | undefined) {
  const risks = new Map(rating?.atRisk?.map((r) => [r.path, r]));
  return (path: string) => {
    const risk = risks.get(path);
    return {
      uses: risk?.uses ?? 0,
      untested: risk?.untested ?? 0,
      isBackdated: !!risk?.backdated,
      isAtRisk: !!risk,
    };
  };
}

/** Every changed file with what there is to know of it before it is opened. */
export function changedFiles(
  s: Pick<State, "files" | "categories" | "viewed" | "github" | "drafts">,
  rating: Rating | undefined,
): ChangedFile[] {
  const count = (paths: string[]) => {
    const by = new Map<string, number>();
    for (const p of paths) by.set(p, (by.get(p) ?? 0) + 1);
    return by;
  };
  const gh = readyGitHub(s);
  const comments = count([
    ...(gh?.threads.filter((t) => !t.resolved).map((t) => t.path) ?? []),
    ...s.drafts.filter((d) => !d.replyTo).map((d) => d.path),
  ]);
  const flagged = count(gh?.annotations.filter((a) => a.level !== "notice").map((a) => a.path) ?? []);
  const risk = riskOf(rating);
  return s.files.map((f) => {
    return {
      path: f.name,
      ...stats(f),
      kind: kindOf(s.categories[f.name]),
      viewed: s.viewed.has(f.name),
      ...risk(f.name),
      flagged: flagged.get(f.name) ?? 0,
      comments: comments.get(f.name) ?? 0,
    };
  });
}

/** Which of its files the list shows: all, or those you haven't viewed, have a finding or have a comment. */
export type FileFilter = "all" | "unviewed" | "findings" | "comments";

/**
 * The files each filter keeps of those `shown`. A finding is the co-review's still waiting for your
 * answer, or a scanner's. A comment is one of yours not posted yet, or a thread not resolved.
 */
export function filesBy({
  shown,
  viewed,
  drafts,
  threads,
  findings,
}: {
  shown: string[];
  viewed: ReadonlySet<string>;
  drafts: State["drafts"];
  threads: readonly { path: string; resolved: boolean }[];
  findings: readonly { path: string }[];
}): Record<FileFilter, string[]> {
  const open = new Set(threads.filter((t) => !t.resolved).map((t) => t.path));
  const scanned = new Set(findings.map((f) => f.path));
  const by = { all: shown, unviewed: [] as string[], findings: [] as string[], comments: [] as string[] };
  for (const path of shown) {
    const tally = draftTallyAt(drafts, path);
    if (!viewed.has(path)) by.unviewed.push(path);
    if (tally.findings || scanned.has(path)) by.findings.push(path);
    if (tally.comments || open.has(path)) by.comments.push(path);
  }
  return by;
}

export const linesOf = (f: ChangedFile) => f.add + f.del;
const linesIn = (files: readonly ChangedFile[]) => files.reduce((n, f) => n + linesOf(f), 0);

/** A part of the codebase: its files in the order to read them, and how many lines changed in them. */
export type Part = { name: string; files: ChangedFile[]; lines: number };

/** How a file is drawn (`styles/overview.css`): what is left of it to read, or how far AI got. */
export type Fill = "risk" | "read" | "aside" | "viewed" | "now" | "seen" | "unseen";
/** What a bar starts with, and what a list of files does. */
const ORDER: Fill[] = ["risk", "read", "now", "seen", "unseen", "aside", "viewed"];
export type FillOf = (f: ChangedFile) => Fill;

/** So few files are listed as they are: a part of the codebase would say less than their names. */
export const FEW = 10;

/** The folder every one of these is in, as the names of its path. */
function commonFolder(paths: string[]) {
  const [first = [], ...rest] = paths.map((p) => p.split("/").slice(0, -1));
  let depth = 0;
  while (depth < first.length && rest.every((p) => p[depth] === first[depth])) depth++;
  return first.slice(0, depth);
}

/** These files by the folder they are in, inside the one they all are in; a file right in that one is under its name. */
function byFolder(files: readonly ChangedFile[]) {
  const common = commonFolder(files.map((f) => f.path));
  const own = common.at(-1) ?? "Top folder";
  return Map.groupBy(files, (f) => {
    const [name, inside] = f.path.split("/").slice(common.length);
    return inside === undefined ? own : name;
  });
}

/**
 * The parts of the codebase these files are in, the most lines first. One that holds over half of
 * the lines is told apart by the folders in it: beside it, every other bar would be a speck. None
 * is given for a few files, or where no folder tells them apart.
 */
export function partsOf(files: readonly ChangedFile[], fill: FillOf): Part[] {
  if (files.length <= FEW) return [];
  const part = (name: string, own: ChangedFile[]): Part => ({
    name,
    files: inOrder(own, fill),
    lines: linesIn(own),
  });
  const all = linesIn(files);
  let parts = [...Map.groupBy(files, (f) => areaOf(f.path))].map(([name, own]) => part(name, own));
  for (;;) {
    const large = parts.find((p) => p.lines > all / 2 || parts.length === 1);
    const folders = large && large.files.length > 1 ? byFolder(large.files) : null;
    if (!large || !folders || folders.size === 1) break;
    // Alone, the part it was says nothing; beside others, it says where the folder is.
    const under = parts.length === 1 ? "" : `${large.name}/`;
    const own = large.name.split("/").at(-1);
    parts = [
      ...parts.filter((p) => p !== large),
      ...[...folders].map(([name, inside]) => part(under && name === own ? large.name : `${under}${name}`, inside)),
    ];
  }
  return parts.length === 1 ? [] : parts.sort((a, b) => b.lines - a.lines);
}

/** What to read first is first: by how it is drawn, then the largest. */
export const inOrder = (files: readonly ChangedFile[], fill: FillOf) =>
  files
    .map((f) => ({ f, rank: ORDER.indexOf(fill(f)), lines: linesOf(f) }))
    .sort((a, b) => a.rank - b.rank || b.lines - a.lines)
    .map(({ f }) => f);

/** A stretch of a bar: one file, or the small ones drawn alike together. */
export type Stretch = { fill: Fill; files: ChangedFile[]; lines: number };

/** The share of the longest bar a file needs to be a stretch of its own: with less it is a speck. */
const LEAST = 0.03;

/** A bar's stretches, for files `inOrder`; `longest` is the lines of the longest bar beside it. */
export function stretchesOf(files: readonly ChangedFile[], longest: number, fill: FillOf): Stretch[] {
  const large: Stretch[] = [];
  const small = new Map<Fill, ChangedFile[]>();
  for (const f of files) {
    if (linesOf(f) >= longest * LEAST) large.push({ fill: fill(f), files: [f], lines: linesOf(f) });
    else {
      const kind = fill(f);
      const alike = small.get(kind);
      if (alike) alike.push(f);
      else small.set(kind, [f]);
    }
  }
  return ORDER.flatMap((kind) => {
    const rest = small.get(kind);
    return [
      ...large.filter((s) => s.fill === kind),
      ...(rest ? [{ fill: kind, files: rest, lines: linesIn(rest) }] : []),
    ];
  });
}
