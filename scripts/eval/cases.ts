// A review eval's cases: a change in a repository on this machine, and the findings a good review
// of it raises. They stay on your machine (~/.config/nit/evals/cases by default): a private
// repository's code and its reviews never go into nit's.

import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join, resolve } from "node:path";

/** One finding a good review of the change raises. */
export type Expected = {
  /** A short name for it, for the report. */
  id: string;
  /** The file it is in, from the repository's root. */
  path: string;
  /** The lines it is about, in the changed file: one, or the first and last. */
  lines: [number] | [number, number];
  /**
   * Words of which a review's finding says at least one (case aside), so a finding on the same
   * lines about something else isn't taken for it. Empty: any finding on those lines.
   */
  words?: string[];
};

/** One change to review. */
export type Case = {
  /** Its name: the file's, without `.json`. */
  name: string;
  /** The repository's folder on this machine. */
  repo: string;
  /** The commit the change is against, and the commit with it. */
  base: string;
  head: string;
  /** What a good review raises; none for a change known to be clean. */
  expected: Expected[];
  /** What the change is, as a pull request's description would say: the agent is told it. */
  about?: string;
};

/** Where cases are when no `--cases` is given. */
export const CASES = join(homedir(), ".config", "nit", "evals", "cases");

/** A case read from `file`, or why it isn't one. */
export function readCase(file: string): Case | string {
  let raw: unknown;
  try {
    raw = JSON.parse(readFileSync(file, "utf8"));
  } catch (e) {
    return `${file}: not JSON (${(e as Error).message})`;
  }
  return checked(basename(file, ".json"), raw);
}

/** `raw` as a case, or what is wrong with it. */
export function checked(name: string, raw: unknown): Case | string {
  if (typeof raw !== "object" || raw === null) return `${name}: not an object`;
  const c = raw as Record<string, unknown>;
  for (const key of ["repo", "base", "head"] as const) {
    if (typeof c[key] !== "string" || !c[key]) return `${name}: ${key} is a string it needs`;
  }
  if (!Array.isArray(c["expected"])) return `${name}: expected is a list (empty for a clean change)`;
  for (const [i, e] of (c["expected"] as unknown[]).entries()) {
    const f = e as Record<string, unknown>;
    const lines = f?.["lines"];
    const isLines =
      Array.isArray(lines) &&
      (lines.length === 1 || lines.length === 2) &&
      lines.every((n) => Number.isInteger(n) && (n as number) > 0);
    if (typeof f?.["id"] !== "string" || typeof f["path"] !== "string" || !isLines)
      return `${name}: expected[${i}] needs id, path and lines ([line] or [first, last])`;
    const words = f["words"];
    if (words !== undefined && !(Array.isArray(words) && words.every((w) => typeof w === "string")))
      return `${name}: expected[${i}].words is a list of strings`;
  }
  const about = typeof c["about"] === "string" ? c["about"] : undefined;
  return {
    name,
    repo: resolve((c["repo"] as string).replace(/^~(?=\/|$)/, homedir())),
    base: c["base"] as string,
    head: c["head"] as string,
    expected: c["expected"] as Expected[],
    ...(about !== undefined ? { about } : {}),
  };
}

/** Every case in `dir`, and what is wrong with the files that aren't one. */
export function readCases(dir: string): { cases: Case[]; problems: string[] } {
  if (!existsSync(dir)) return { cases: [], problems: [`no folder of cases at ${dir}`] };
  const cases: Case[] = [];
  const problems: string[] = [];
  for (const file of readdirSync(dir).filter((f) => f.endsWith(".json")).sort()) {
    const read = readCase(join(dir, file));
    if (typeof read === "string") problems.push(read);
    else cases.push(read);
  }
  return { cases, problems };
}

/** Whether the case's repository has both commits; why not when it doesn't. */
export function reachable(c: Case): string | null {
  if (!existsSync(join(c.repo, ".git")) && !existsSync(join(c.repo, "HEAD")))
    return `${c.name}: no git repository at ${c.repo}`;
  for (const commit of [c.base, c.head]) {
    try {
      execFileSync("git", ["-C", c.repo, "cat-file", "-e", `${commit}^{commit}`], { stdio: "ignore" });
    } catch {
      return `${c.name}: ${c.repo} has no commit ${commit}`;
    }
  }
  return null;
}
