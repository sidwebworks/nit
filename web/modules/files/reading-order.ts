import { oncePer } from "~/shared/lib/memo";
import { count } from "~/shared/lib/words";
import type { Rating, RatingRisk } from "~/shared/server/code";
import { type ChangedFile, FEW, inOrder, type Kind, linesOf, type Part, partsOf } from "./change-parts";

/** The order to read a change in: what can break first, the code by where it is, then what only needs a skim. */
export type Stage = {
  id: "closely" | "code" | "skim";
  files: ChangedFile[];
  /** Its files by part of the codebase, or by what they are; none where the files say it better themselves. */
  groups: Part[];
};

/** What a kind of file is called where it stands for its files. */
export const KIND_NAME: Record<Exclude<Kind, "read">, string> = {
  tests: "Tests",
  docs: "Docs",
  reformatted: "Moved or reformatted",
  generated: "Generated",
};
const KINDS = Object.keys(KIND_NAME) as (keyof typeof KIND_NAME)[];

const fill = (f: ChangedFile) => (f.viewed ? "viewed" : "read");

/** How far a risk reaches: a migration out of order first, then the most used. */
const weigh = (a: ChangedFile, b: ChangedFile) =>
  Number(a.viewed) - Number(b.viewed) || Number(b.isBackdated) - Number(a.isBackdated) || b.uses - a.uses;

export function stagesOf(files: readonly ChangedFile[]): Stage[] {
  const closely = files.filter((f) => f.isAtRisk).toSorted(weigh);
  const rest = files.filter((f) => !f.isAtRisk);
  const code = inOrder(
    rest.filter((f) => f.kind === "read"),
    fill,
  );
  const skim = KINDS.flatMap((kind) => {
    const own = inOrder(
      rest.filter((f) => f.kind === kind),
      fill,
    );
    return own.length ? [{ name: KIND_NAME[kind], files: own, lines: own.reduce((n, f) => n + linesOf(f), 0) }] : [];
  });
  const skimmed = skim.flatMap((g) => g.files);
  return [
    { id: "closely", files: closely, groups: [] },
    { id: "code", files: code, groups: partsOf(code, fill) },
    // Few enough are listed as they are: a group of one or two says less than their names.
    { id: "skim", files: skimmed, groups: files.length > FEW && skimmed.length > 3 ? skim : [] },
  ];
}

/** The file to read next: the first in that order you haven't viewed, of those the file list shows. */
export function nextToRead(stages: readonly Stage[], isShown: (path: string) => boolean): string | null {
  const next = stages
    .flatMap((s) => (s.groups.length ? s.groups.flatMap((g) => g.files) : s.files))
    .find((f) => !f.viewed && isShown(f.path));
  return next?.path ?? null;
}

const risksByPath = oncePer((rating: Rating) => Map.groupBy(rating.risks, (r) => r.path));

/** The rating's risks in the file at `path`, in the rating's order. */
const risksAt = (rating: Rating, path: string): readonly RatingRisk[] => risksByPath(rating).get(path) ?? [];

/** Why to look closely at a file, each reason with its number apart. */
export function reasonsOf(f: ChangedFile, rating: Rating | undefined): { n: string; words: string }[] {
  // The rating names only what the most places use: the other files say how many.
  const top = rating && risksAt(rating, f.path).find((r) => r.kind === "callers" && r.uses === f.uses);
  const what = top?.kind === "callers" ? `${top.name}${top.removed ? ", which is gone" : ""}` : "it";
  return [
    ...(f.isBackdated ? [{ n: "", words: "dated before the newest migration" }] : []),
    ...(f.uses ? [{ n: count(f.uses), words: `${f.uses === 1 ? "place uses" : "places use"} ${what}` }] : []),
  ];
}

/** Where a risk in this file is, so its row opens there and not at the top. */
export const riskIn = (path: string, rating: Rating | undefined): RatingRisk | undefined =>
  rating && risksAt(rating, path).find((r) => r.kind !== "found");
