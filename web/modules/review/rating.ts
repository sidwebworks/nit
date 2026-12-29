import { basename, counted } from "~/shared/lib/words";
import type { Rating, RatingLevel, RatingRisk } from "~/shared/server/code";

/**
 * The words for a review's rating (`server/rating.rs`), shared by the review's header, its pull
 * request panel and the Launchpad. Size is said in grey; only a risk is coloured.
 */

export const LEVEL: Record<RatingLevel, string> = {
  quick: "Quick",
  light: "Light",
  medium: "Medium",
  heavy: "Heavy",
};

/** How many of the meter's four bars a level fills. */
export const BARS: Record<RatingLevel, number> = { quick: 1, light: 2, medium: 3, heavy: 4 };

const file = (path: string) => basename(path);

/** A risk in a few words, for a chip on a row. */
export function riskChip(r: RatingRisk): string {
  switch (r.kind) {
    case "callers":
      return counted(r.uses, "place");
    case "backdated":
      return "Out of order";
    case "untested":
      return `${r.count} untested`;
    case "found":
      return `${r.count} found by AI`;
  }
}

/** A risk as a line of the breakdown. */
export function riskLine(r: RatingRisk): string {
  switch (r.kind) {
    case "callers":
      return r.removed
        ? `${r.name} removed; ${counted(r.uses, "place")} still use${r.uses === 1 ? "s" : ""} it`
        : `${r.name} changed shape; ${counted(r.uses, "place")} use${r.uses === 1 ? "s" : ""} it`;
    case "backdated":
      return "Migration dated before the base's newest";
    case "untested":
      return r.count === 1 ? `${r.name} changed and no test uses it` : `${r.count} changes no test uses`;
    case "found":
      return r.count === 1 ? r.said : `${r.said} And ${r.count - 1} more`;
  }
}

/** What a risk's line says on hover: the detail its few words leave out. */
export function riskWhy(r: RatingRisk): string {
  switch (r.kind) {
    case "callers": {
      const more = r.others
        ? ` ${counted(r.others, "more changed name")} ${r.others === 1 ? "is" : "are"} used outside it too.`
        : "";
      return `Places outside the change that use ${r.name} may break.${more} Open it to see where.`;
    }
    case "backdated":
      return `${file(r.path)} sorts before ${r.newest}: a database that ran the newer one runs it out of order, or never.`;
    case "untested":
      return `No test uses ${r.count === 1 ? "it" : `them; ${r.name} in ${file(r.path)} is the first`}, in the change or outside it.`;
    case "found":
      return "A co-review found this and nit checked the code it cites. It's a proposed comment there: dismiss it if it's wrong.";
  }
}

/** The breakdown's first line: the code to read, and what the rest of the change was. */
export function readLine(r: Rating): string {
  if (!r.read) return r.total ? "No code to read" : "No changes";
  return `${counted(r.read, "line")} to read in ${counted(r.files, "file")}`;
}

/** The parts of the codebase the code is in: "payments, invoicing and 2 more". */
export function areasLine(areas: string[]): string | null {
  if (areas.length < 2) return null;
  // "and 1 more" says less than the name it stands for.
  if (areas.length <= 4) return `${areas.length} areas: ${areas.slice(0, -1).join(", ")} and ${areas.at(-1)}`;
  return `${areas.length} areas: ${areas.slice(0, 3).join(", ")} and ${areas.length - 3} more`;
}

/** The bar's parts, in its order: what to read first, what needs none last. Empty ones are left out. */
export function parts(r: Rating): { key: string; label: string; lines: number }[] {
  return [
    { key: "read", label: "Code to read", lines: r.read },
    { key: "tests", label: "Tests", lines: r.tests },
    { key: "docs", label: "Docs", lines: r.docs },
    { key: "reformatted", label: "Reformatted, moved or copied", lines: r.reformatted },
    { key: "generated", label: "Generated and lock files", lines: r.generated },
  ].filter((p) => p.lines > 0);
}

/** What the ring's colour says: "2 risks", or "no risks found". */
export const risksLabel = (r: Rating) => (r.risks.length ? counted(r.risks.length, "risk") : "no risks found");

/** The ring's tooltip and name: its level and what its colour says, "Heavy review, 2 risks". */
export function levelLabel(r: Rating): string {
  return `${LEVEL[r.level]} review, ${risksLabel(r)}`;
}

export const NO_RISKS_WHY =
  "Nothing outside the change uses what it changed the shape of, no migration is out of order, and a test in the change touches each change.";
