import { ago } from "~/shared/lib/date";
import type { LineAuthors, LineCommit, LineRun } from "~/shared/server/repo";
import type { Side } from "~/shared/server/wire";
import type { Who } from "~/shared/state/state";

/**
 * Who last changed each line of a file (`file.lineAuthors`), as People and the diff read it:
 * the author of a line, each person's share of the lines on screen, the words after a line, and
 * the @-names of the people you picked. Nothing here reads the page.
 */

/** How many people can be picked at once: each has a colour of its own in the diff. */
export const MOST_PICKED = 6;

/** A line's author: who and the commit, or that it isn't committed yet. */
export type LineAuthorOf = { person: number; commit: LineCommit } | { uncommitted: true };

/** The run a line is in, by halving: a file of 100,000 lines has thousands of runs. */
function runOf(runs: readonly LineRun[], line: number): LineRun | null {
  let [lo, hi] = [0, runs.length];
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const run = runs[mid];
    if (run !== undefined && run.line + run.lines <= line) lo = mid + 1;
    else hi = mid;
  }
  const run = runs[lo];
  return run && run.line <= line ? run : null;
}

/** Who last changed a line: on the new side as the checkout has it, on the old side as the base had it. */
export function authorOf(authors: LineAuthors, side: Side, line: number): LineAuthorOf | null {
  const run = runOf(side === "additions" ? authors.new : authors.old, line);
  if (!run) return null;
  if (run.commit === null) return { uncommitted: true };
  const commit = authors.commits[run.commit];
  return commit ? { person: commit.person, commit } : null;
}

/** The person as People and the copied @-names know them. */
export const whoOf = (p: { name: string; handle: string | null; email: string | null }): Who => ({
  name: p.name,
  handle: p.handle,
  email: p.email,
});

const lower = (s: string | null | undefined) => s?.trim().toLowerCase() || null;

/** One person, by their login, an email or their name: lists read from git and from CODEOWNERS meet here. */
export function isSamePerson(a: Who, b: Who) {
  const [ah, bh, ae, be] = [lower(a.handle), lower(b.handle), lower(a.email), lower(b.email)];
  if (ah && bh) return ah === bh;
  if (ae && be && ae === be) return true;
  return lower(a.name) === lower(b.name);
}

/** Where a person is among those picked, or -1: their colour in the diff. */
export const pickedAt = (picked: readonly Who[], who: Who) => picked.findIndex((p) => isSamePerson(p, who));

/** Picks a person, or lets them go when they are picked. The oldest goes past [`MOST_PICKED`]. */
export function toggled(picked: readonly Who[], who: Who): Who[] {
  const at = pickedAt(picked, who);
  if (at >= 0) return picked.filter((_, i) => i !== at);
  return [...picked, who].slice(-MOST_PICKED);
}

/** How many of the lines on screen each person last changed, the most first, and how many aren't committed. */
export function linesByPerson(
  authors: LineAuthors,
  rows: readonly { side: Side; line: number }[],
): { people: { person: number; lines: number }[]; uncommitted: number; lines: number } {
  const counts = new Map<number, number>();
  let uncommitted = 0;
  let lines = 0;
  for (const row of rows) {
    const of = authorOf(authors, row.side, row.line);
    if (!of) continue;
    lines++;
    if ("uncommitted" in of) uncommitted++;
    else counts.set(of.person, (counts.get(of.person) ?? 0) + 1);
  }
  const people = [...counts]
    .map(([person, n]) => ({ person, lines: n }))
    .sort(
      (a, b) =>
        b.lines - a.lines || (authors.people[a.person]?.name ?? "").localeCompare(authors.people[b.person]?.name ?? ""),
    );
  return { people, uncommitted, lines };
}

/** What a line says after its code: "Ada · 3d ago", or that it isn't committed. */
export function blameLabel(authors: LineAuthors, of: LineAuthorOf, when = ago): string {
  if ("uncommitted" in of) return "Not committed yet";
  const person = authors.people[of.person];
  const name = person?.role === "you" ? "You" : (person?.name ?? "Unknown");
  return `${name} · ${when(of.commit.at)}`;
}

/** The people picked as a review request names them: their @login, else their name. */
export function mentions(picked: readonly Who[]) {
  return picked.map((p) => p.handle ?? p.name).join(" ");
}

/** Each of a file's people as picked: their place among the picked (their colour), or -1. */
export const pickedIndexes = (authors: LineAuthors, picked: readonly Who[]) =>
  authors.people.map((p) => pickedAt(picked, whoOf(p)));

/** How a row of the diff is marked: whose colour it takes ("p" for the person pointed at), and its words after the code. */
export type RowMark = { who: string | null; label: string | null };

/**
 * The marks of the rows drawn, in the order they are drawn. A picked person's lines take their
 * colour; the one pointed at in People, if not picked, a plain one. With blame on, a line says
 * who wrote it where a run of one commit's lines starts, not on every line: a row after a gap, or
 * after another commit's line on its side, says it again.
 */
export function rowMarks(
  authors: LineAuthors,
  drawn: readonly { side: Side; line: number }[],
  {
    picked,
    pointed,
    withLabels,
    when = ago,
  }: { picked: readonly number[]; pointed: number; withLabels: boolean; when?: (ms: number) => string },
): RowMark[] {
  const last: Partial<Record<Side, { line: number; key: number }>> = {};
  return drawn.map(({ side, line }) => {
    const of = authorOf(authors, side, line);
    if (!of) {
      delete last[side];
      return { who: null, label: null };
    }
    const person = "uncommitted" in of ? -1 : of.person;
    const at = person >= 0 ? (picked[person] ?? -1) : -1;
    const who = at >= 0 ? String(at) : person >= 0 && person === pointed ? "p" : null;
    // Which commit, or -1 for lines not committed: a run is one of either.
    const key = "uncommitted" in of ? -1 : authors.commits.indexOf(of.commit);
    const before = last[side];
    const starts = !before || before.line !== line - 1 || before.key !== key;
    last[side] = { line, key };
    return { who, label: withLabels && starts ? blameLabel(authors, of, when) : null };
  });
}

/** The runs of lines on screen each picked person wrote, for the minimap: one per side, line after line. */
export function pickedRuns(
  authors: LineAuthors,
  shown: readonly { side: Side; line: number }[],
  picked: readonly number[],
) {
  const runs: { side: Side; start: number; end: number; at: number }[] = [];
  for (const { side, line } of shown) {
    const of = authorOf(authors, side, line);
    const at = of && !("uncommitted" in of) ? (picked[of.person] ?? -1) : -1;
    if (at < 0) continue;
    const run = runs.findLast((r) => r.side === side);
    if (run && run.at === at && run.end === line - 1) run.end = line;
    else runs.push({ side, start: line, end: line, at });
  }
  return runs;
}
