import type { FileDiffMetadata } from "@pierre/diffs";
import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import { isSamePerson, pickedIndexes, rowMarks, whoOf } from "~/modules/people/line-authors";
import { lineAuthorsQuery } from "~/shared/server/query";
import type { LineAuthors } from "~/shared/server/repo";
import { useStore } from "~/shared/state/state";
import { rootIn, sideOf, watchRows } from "./code-view";

/**
 * Whose lines are whose, drawn on the review's diff: the lines of the people picked in People
 * take their colour (`data-nit-who`), and with blame on, a run of one commit's lines says who and
 * when after its code (`data-nit-blame`, drawn by `::after` in DIFF_CSS, so copying the code
 * leaves it out). Both are attributes on Pierre's rows, put back as it draws rows anew.
 */

const WHO = "data-nit-who";
const BLAME = "data-nit-blame";

function set(row: HTMLElement, name: string, value: string | null) {
  if (value === null) row.removeAttribute(name);
  else if (row.getAttribute(name) !== value) row.setAttribute(name, value);
}

function clear(roots: readonly ShadowRoot[]) {
  for (const root of roots)
    for (const row of root.querySelectorAll<HTMLElement>(`[${WHO}], [${BLAME}]`)) {
      row.removeAttribute(WHO);
      row.removeAttribute(BLAME);
    }
}

/**
 * Marks the rows of `file` while anyone is picked or pointed at in People, or blame is on; the
 * lines' authors are read only then. `isSince`: the old side is your viewed copy, which git
 * didn't write, so only the new side is marked. What it marks with, for the minimap and the card.
 */
export function useLineMarks(file: FileDiffMetadata, scroller: HTMLElement | null, isSince: boolean) {
  const rev = useStore((s) => s.rev);
  const withLabels = useStore((s) => s.prefs.blame);
  const picked = useStore((s) => s.picked);
  const pointedAt = useStore((s) => s.pointedAt);
  const isWanted = withLabels || picked.length > 0 || pointedAt !== null;
  const { data: authors } = useQuery({ ...lineAuthorsQuery(rev, file.name), enabled: isWanted });
  const shown = isWanted ? authors : undefined;

  useEffect(() => {
    if (!scroller || !shown) return;
    const roots = rootIn(scroller);
    const pickedAt = pickedIndexes(shown, picked);
    const pointed = pointedAt ? shown.people.findIndex((p) => isSamePerson(whoOf(p), pointedAt)) : -1;
    const paint = (all: readonly ShadowRoot[]) => {
      for (const root of all) paintRows(root, shown, { picked: pickedAt, pointed, withLabels, isSince });
    };
    const watching = watchRows(roots, paint, ["data-line", "data-line-type"]);
    return () => {
      watching.dispose();
      clear(roots());
    };
  }, [scroller, shown, picked, pointedAt, withLabels, isSince]);

  return shown;
}

function paintRows(
  root: ShadowRoot,
  authors: LineAuthors,
  { isSince, ...how }: { picked: number[]; pointed: number; withLabels: boolean; isSince: boolean },
) {
  const rows = [...root.querySelectorAll<HTMLElement>("[data-line]")].flatMap((row) => {
    const side = sideOf(row);
    const line = Number(row.dataset["line"]);
    return Number.isInteger(line) && !(isSince && side === "deletions") ? [{ row, side, line }] : [];
  });
  // In the order they are read, each side top to bottom: Pierre may keep a reused row where it was.
  rows.sort((a, b) => (a.side === b.side ? a.line - b.line : a.side === "deletions" ? -1 : 1));
  const marks = rowMarks(authors, rows, how);
  rows.forEach(({ row }, i) => {
    const mark = marks[i];
    if (!mark) return;
    set(row, WHO, mark.who);
    set(row, BLAME, mark.label);
  });
}
