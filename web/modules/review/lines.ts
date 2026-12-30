import type { FileDiffMetadata } from "@pierre/diffs";
import { prepareFileTreeInput } from "@pierre/trees";
import { oncePer } from "~/shared/lib/memo";
import type { TokenDiff } from "~/shared/server/code";
import type { Revert } from "~/shared/server/types";
import type { Prefs, Side } from "~/shared/server/wire";
import { countsOf } from "./patch-files";

/**
 * A line the cursor can stop on. `changed` is false for unchanged context lines; `at` is where
 * its text is in its side's lines (`additionLines` or `deletionLines`).
 */
export type Row = { side: Side; line: number; changeStart: boolean; changed: boolean; at: number };

type At = { side: Side; line: number };

/**
 * Each side's rows of a list of rows, as their indexes in it: on a side the lines only go up, so a
 * line is found by halving, not by going over a file's 100,000 rows on every cursor move.
 */
const sidesOf = oncePer((r: readonly Row[]) => {
  const sides: Record<Side, number[]> = { additions: [], deletions: [] };
  for (const [i, row] of r.entries()) sides[row.side].push(i);
  return sides;
});

/** The index in `r` of `line` on `side`, or -1. */
function indexOfLine(r: readonly Row[], side: Side, line: number): number {
  const on = sidesOf(r)[side];
  let [lo, hi] = [0, on.length];
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const at = on[mid];
    const row = at === undefined ? undefined : r[at];
    if (row && row.line < line) lo = mid + 1;
    else hi = mid;
  }
  const at = on[lo];
  return at !== undefined && r[at]?.line === line ? at : -1;
}

/** Where the point is among the rows, or -1. */
export const rowIndexOf = (r: readonly Row[], p: At | null) => (p ? indexOfLine(r, p.side, p.line) : -1);

/** The rows each change starts at, top to bottom. */
export const changeStartsOf = oncePer((r: readonly Row[]): readonly number[] =>
  r.flatMap((x, i) => (x.changeStart ? [i] : [])),
);

/**
 * Which change the point is in, or the last one above it, counted from 1: 0 above the first, or
 * with no point. `of` is how many changes the rows hold.
 */
export function changeAt(r: readonly Row[], p: At | null): { at: number; of: number } {
  const starts = changeStartsOf(r);
  const here = rowIndexOf(r, p);
  if (here < 0) return { at: 0, of: starts.length };
  let [lo, hi] = [0, starts.length];
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const start = starts[mid];
    if (start !== undefined && start <= here) lo = mid + 1;
    else hi = mid;
  }
  return { at: lo, of: starts.length };
}

/**
 * Every line the cursor can stop on, in reading order: context and additions by new line,
 * deletions by old line. With `full`, the unchanged lines between hunks are included too (the
 * file must carry its full text, i.e. not be partial).
 */
export const rows = (file: FileDiffMetadata, full = false): readonly Row[] =>
  full && !file.isPartial ? wholeRows(file) : hunkRows(file);

/**
 * The rows of a file, at its hunks and whole: a long one has thousands, and each cursor move asks
 * several times. The whole file's rows hold its hunks' row objects, not copies of them.
 */
const hunkRows = oncePer(hunkRowsOf);
const wholeRows = oncePer((file: FileDiffMetadata): readonly Row[] => wholeRowsOf(file, hunkRows(file)));

/** `hunk`, the file's hunk rows, with the unchanged lines around each hunk put between. */
function wholeRowsOf(file: FileDiffMetadata, hunk: readonly Row[]) {
  const out: Row[] = [];
  const context = (from: number, to: number) => {
    for (let l = from; l <= to; l++)
      out.push({ side: "additions", line: l, changeStart: false, changed: false, at: l - 1 });
  };
  let taken = 0;
  let nextNew = 1;
  for (const h of file.hunks) {
    context(nextNew, h.additionStart - 1);
    let count = 0;
    let added = 0;
    for (const part of h.hunkContent) {
      const [del, add] = part.type === "context" ? [0, part.lines] : [part.deletions, part.additions];
      count += del + add;
      added += add;
    }
    for (const end = taken + count; taken < end; taken++) {
      const row = hunk[taken];
      if (row) out.push(row);
    }
    nextNew = h.additionStart + added;
  }
  context(nextNew, file.additionLines.length);
  return out;
}

function hunkRowsOf(file: FileDiffMetadata) {
  const out: Row[] = [];
  for (const hunk of file.hunks) {
    let oldLine = hunk.deletionStart;
    let newLine = hunk.additionStart;
    for (const part of hunk.hunkContent) {
      if (part.type === "context") {
        for (let i = 0; i < part.lines; i++)
          out.push({
            side: "additions",
            line: newLine++,
            changeStart: false,
            changed: false,
            at: part.additionLineIndex + i,
          });
        oldLine += part.lines;
        continue;
      }
      for (let i = 0; i < part.deletions; i++)
        out.push({
          side: "deletions",
          line: oldLine++,
          changeStart: i === 0,
          changed: true,
          at: part.deletionLineIndex + i,
        });
      for (let i = 0; i < part.additions; i++)
        out.push({
          side: "additions",
          line: newLine++,
          changeStart: i === 0 && part.deletions === 0,
          changed: true,
          at: part.additionLineIndex + i,
        });
    }
  }
  return out;
}

/**
 * Each part of each hunk with the old and new line numbers it starts at, and the parts beside it
 * in its hunk. `hunkRowsOf` keeps its own count: it runs for every file drawn.
 */
function* partsOf(file: FileDiffMetadata) {
  for (const hunk of file.hunks) {
    let oldLine = hunk.deletionStart;
    let newLine = hunk.additionStart;
    const parts = hunk.hunkContent;
    for (const [i, part] of parts.entries()) {
      yield { part, previous: parts[i - 1], next: parts[i + 1], oldLine, newLine };
      oldLine += part.type === "context" ? part.lines : part.deletions;
      newLine += part.type === "context" ? part.lines : part.additions;
    }
  }
}

/** The runs of changed lines on each side, top to bottom. */
export function changeRuns(file: FileDiffMetadata): { side: Side; start: number; end: number }[] {
  const runs: { side: Side; start: number; end: number }[] = [];
  for (const { part, oldLine, newLine } of partsOf(file)) {
    if (part.type === "context") continue;
    if (part.deletions) runs.push({ side: "deletions", start: oldLine, end: oldLine + part.deletions - 1 });
    if (part.additions) runs.push({ side: "additions", start: newLine, end: newLine + part.additions - 1 });
  }
  return runs;
}

/**
 * The text of the lines from `start` to `end` on one side, from the diff itself; null when it
 * doesn't hold them all (a fold in a file whose full text isn't in yet).
 */
export function textOfLines(file: FileDiffMetadata, side: Side, start: number, end: number): string | null {
  const held = rows(file, !file.isPartial);
  const text: string[] = [];
  for (let line = start; line <= end; line++) {
    const at = indexOfLine(held, side, line);
    if (at === -1) return null;
    const row = held[at];
    if (!row) return null;
    text.push(rowText(file, row));
  }
  return text.join("\n");
}

/** A row's text, without its line break. */
export function rowText(file: FileDiffMetadata, row: Row) {
  const lines = row.side === "deletions" ? file.deletionLines : file.additionLines;
  return (lines[row.at] ?? "").replace(/\r?\n$/, "");
}

/**
 * The rows from one point to another (either order), as the diff shows them: in the split view
 * only the column the selection is in (`old` or `new`), in the unified view `both`. A point on an
 * unchanged line in the old column is found by its new line. Null when a point isn't a row.
 */
export function rowsBetween(
  file: FileDiffMetadata,
  full: boolean,
  from: { side: Side; line: number },
  to: { side: Side; line: number },
  column: "old" | "new" | "both",
): Row[] | null {
  const r = rows(file, full);
  const indexOf = (p: { side: Side; line: number }) => {
    const i = indexOfLine(r, p.side, p.line);
    const moved = i === -1 && p.side === "deletions" ? diffLineAt(file, p) : null;
    return moved ? indexOfLine(r, "additions", moved.new) : i;
  };
  const iFrom = indexOf(from);
  const iTo = indexOf(to);
  const a = Math.min(iFrom, iTo);
  const b = Math.max(iFrom, iTo);
  if (a === -1) return null;
  return r
    .slice(a, b + 1)
    .filter((x) =>
      column === "old" ? !(x.side === "additions" && x.changed) : column === "new" ? x.side === "additions" : true,
    );
}

/**
 * A line the diff itself holds (not one only the whole file shows), as a host's diff page counts
 * it: its own number on its side, and where the other side's count stands at it. An added line
 * has the old line that would come next; a removed one, the new line that would. Null for a line
 * outside every hunk.
 */
export function diffLineAt(
  file: FileDiffMetadata,
  at: { side: Side; line: number },
): { old: number; new: number } | null {
  const within = (start: number, count: number) => at.line >= start && at.line < start + count;
  for (const { part, oldLine, newLine } of partsOf(file)) {
    if (part.type === "context") {
      if (at.side === "additions" && within(newLine, part.lines))
        return { old: oldLine + at.line - newLine, new: at.line };
      if (at.side === "deletions" && within(oldLine, part.lines))
        return { old: at.line, new: newLine + at.line - oldLine };
      continue;
    }
    if (at.side === "deletions" && within(oldLine, part.deletions)) return { old: at.line, new: newLine };
    if (at.side === "additions" && within(newLine, part.additions))
      return { old: oldLine + part.deletions, new: at.line };
  }
  return null;
}

/** Lines of unchanged context kept on each side of a change, so the file is checked around it too. */
const REVERT_CONTEXT = 3;

/**
 * The change at `at` (a run of removed and added lines), as its revert: the base's lines back
 * in its place. The context around it is taken from the new side, so it is what the file holds
 * even where the diff hides whitespace changes. Null off a change, or in a deleted file.
 */
export function revertAt(file: FileDiffMetadata, at: { side: Side; line: number }): Revert | null {
  if (file.type === "deleted") return null;
  const text = (lines: string[], from: number, count: number) =>
    lines.slice(from, from + count).map((l) => l.replace(/\n$/, ""));
  for (const { part, previous, next, newLine, oldLine } of partsOf(file)) {
    if (part.type === "context") continue;
    const inside =
      at.side === "deletions"
        ? at.line >= oldLine && at.line < oldLine + part.deletions
        : at.line >= newLine && at.line < newLine + part.additions;
    if (!inside) continue;
    const before = previous?.type === "context" ? Math.min(REVERT_CONTEXT, previous.lines) : 0;
    const after = next?.type === "context" ? Math.min(REVERT_CONTEXT, next.lines) : 0;
    const head =
      previous?.type === "context"
        ? text(file.additionLines, previous.additionLineIndex + previous.lines - before, before)
        : [];
    const tail = next?.type === "context" ? text(file.additionLines, next.additionLineIndex, after) : [];
    return {
      start: newLine - before,
      expect: [...head, ...text(file.additionLines, part.additionLineIndex, part.additions), ...tail],
      put: [...head, ...text(file.deletionLines, part.deletionLineIndex, part.deletions), ...tail],
    };
  }
  return null;
}

/** Line numbers changed on each side of a file, in order: added lines (new) and removed lines (old). */
export function changedLines(file: FileDiffMetadata) {
  const added: number[] = [];
  const removed: number[] = [];
  for (const r of rows(file)) if (r.changed) (r.side === "additions" ? added : removed).push(r.line);
  return { added, removed };
}

/** Whether the sorted `lines` hold `line`. */
export const holdsLine = (lines: readonly number[], line: number) => firstInRange(lines, line, line) !== undefined;

/** In a sorted list of changed lines, find the first one inside a symbol's span. */
export function firstInRange(lines: readonly number[], start: number, end: number) {
  let lo = 0;
  let hi = lines.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const line = lines[mid];
    if (line !== undefined && line < start) lo = mid + 1;
    else hi = mid;
  }
  const found = lines[lo];
  return found !== undefined && found <= end ? found : undefined;
}

/** Lines added and removed in the file. */
export function stats(file: FileDiffMetadata) {
  const counted = countsOf(file);
  if (counted) return counted;
  let add = 0;
  let del = 0;
  for (const h of file.hunks) {
    add += h.additionLines;
    del += h.deletionLines;
  }
  return { add, del };
}

/**
 * Files in the sidebar tree's order: folders first at each level, then by name. The tree
 * (@pierre/trees, `presorted: true`) throws on input in any other order, so this asks it. It
 * throws on a path given twice too, which blanks the whole review, so a repeat is left out: the
 * first entry for a path stands.
 */
export function inTreeOrder<T extends { name: string }>(files: T[]): T[] {
  const byName = new Map<string, T>();
  for (const f of files) if (!byName.has(f.name)) byName.set(f.name, f);
  const ordered: T[] = [];
  for (const path of prepareFileTreeInput([...byName.keys()]).paths) {
    const file = byName.get(path);
    if (file) ordered.push(file);
  }
  return ordered;
}

/** A diff of at most this many characters, both sides counted, is highlighted as it is drawn. */
export const HIGHLIGHT_AT_ONCE = 100_000;

/**
 * The file with nothing marked inside its changed lines, for while the token diff is on its way.
 * Marks given with a file stand in for the ones the highlighter would work out: these are none.
 */
export const withoutMarks = (file: FileDiffMetadata): FileDiffMetadata => ({
  ...file,
  cacheKey: `${file.cacheKey}:unmarked`,
  spanDecorations: { additions: {}, deletions: {} },
});

/** How the highlighter marks what changed inside a line; by syntax, the word diff stands where nit can't read a language. */
export const lineDiffOf = (inline: Prefs["inlineChanges"]) =>
  inline === "word" || inline === "syntax" ? ("word-alt" as const) : inline;

/**
 * The file with its syntax-token highlights attached, for nit's patch to Pierre to draw in place
 * of its word diff. The server keys them by line number; Pierre wants them by index into the
 * file's own lines, which differs once a file carries its full text.
 */
export function withTokenDiff(file: FileDiffMetadata, d: TokenDiff): FileDiffMetadata {
  const additions: Record<number, [number, number][]> = {};
  const deletions: Record<number, [number, number][]> = {};
  for (const { part, oldLine, newLine } of partsOf(file)) {
    if (part.type === "context") continue;
    for (let i = 0; i < part.deletions; i++) {
      const spans = d.deletions[oldLine + i];
      if (spans) deletions[part.deletionLineIndex + i] = spans;
    }
    for (let i = 0; i < part.additions; i++) {
      const spans = d.additions[newLine + i];
      if (spans) additions[part.additionLineIndex + i] = spans;
    }
  }
  return { ...file, cacheKey: `${file.cacheKey}:syntax`, spanDecorations: { additions, deletions } };
}

/**
 * Whether a file's two sides have as many lines around its hunks, so the unchanged lines pair up.
 * They don't where a hidden change (a call reflowed over more lines) was cut from the patch, or
 * where the file changed on disk since the patch was read; the diff can't draw those lines.
 */
export function linesUp(file: FileDiffMetadata): boolean {
  // A side with no lines in a hunk starts after the line it names.
  const before = (start: number, count: number) => start - (count === 0 ? 0 : 1);
  let gap = 0; // how far the new side is ahead of the old
  for (const h of file.hunks) {
    const added = before(h.additionStart, h.additionCount);
    const removed = before(h.deletionStart, h.deletionCount);
    if (added - removed !== gap) return false;
    gap += h.additionCount - h.deletionCount;
  }
  return file.additionLines.length - file.deletionLines.length === gap;
}
