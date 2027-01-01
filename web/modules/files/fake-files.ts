import type { ChangedFile } from "./change-parts";

/** A changed file for tests: five lines added, nothing flagged or viewed, unless `more` says so. */
export const changedFile = (path: string, more: Partial<ChangedFile> = {}): ChangedFile => ({
  path,
  add: 5,
  del: 0,
  kind: "read",
  viewed: false,
  uses: 0,
  isBackdated: false,
  isAtRisk: false,
  flagged: 0,
  comments: 0,
  ...more,
});
