import type { Revert as RevertBody } from "./nit";
import type { Commit, CommitSize } from "./repo";
import type { Lens, LiveEvent } from "./wire";

/** Your coding agent's place in the review: listening, and the comments it took and hasn't answered. */
export type Desk = Omit<Extract<LiveEvent, { type: "desk" }>, "type">;

/** The co-review lenses as the page names them. */
export const LENSES = Object.entries({
  general: "General",
  structure: "Structure",
  security: "Security",
  data: "Data and migrations",
  api: "API compatibility",
  performance: "Performance",
  risks: "Hidden risks",
} satisfies Record<Lens, string>).map(([id, label]) => ({ id: id as Lens, label }));

/** A change to put back in a file: `POST /api/v1/reviews/{id}/reverts`'s body less the path, which the call names. */
export type Revert = Omit<RevertBody, "path">;

/** A commit with what it changed, as the commits page shows it. */
export type SizedCommit = Commit & CommitSize;

/**
 * How the code under review moved since the page loaded it (nit's watcher, or GitHub), and how
 * many changes to the working tree nit had seen then: null for a change on GitHub, which only a
 * refresh brings here.
 */
export type Stale = Omit<Extract<LiveEvent, { type: "stale" }>, "type">;
