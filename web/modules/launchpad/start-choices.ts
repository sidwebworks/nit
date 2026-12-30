import { msOf } from "~/shared/lib/date";
import { shortSha } from "~/shared/lib/words";
import type { Bases, WaitingPullRequest } from "~/shared/server/nit";
import type { Commit, CommitSize } from "~/shared/server/repo";
import { fuzzyMatch } from "~/ui/fuzzy-match";

/** Something to review from here. `target` is what nit opens it by: a branch, a commit or a number. */
export type Choice = {
  target: string;
  group: "Branches" | "Latest commits" | "Waiting for your review" | "As typed";
  name: string;
  /** What it says of itself: a branch's last commit, a commit's or a pull request's title. */
  title: string;
  at: number;
  change?: Pick<CommitSize, "add" | "del">;
};

/** How many of each group show before anything is typed: every group stays in view. */
const FIRST = { Branches: 7, "Latest commits": 5, "Waiting for your review": 5, "As typed": 1 };
const MOST_FOUND = 40;

/** The branches with something to review. A remote's copy of one this clone has too is listed once. */
function branchesOf(bases: Bases) {
  const own = new Set(bases.branches.map((b) => b.name));
  const isCopy = (name: string) => name.includes("/") && own.has(name.slice(name.indexOf("/") + 1));
  return bases.branches.filter((b) => !b.merged && b.name !== bases.base && !isCopy(b.name));
}

/** Everything there is to review in this repository, by group. */
export function startChoices(
  bases: Bases,
  commits: readonly Commit[],
  sizes: Readonly<Record<string, CommitSize>>,
  waiting: readonly WaitingPullRequest[],
) {
  return [
    ...branchesOf(bases).map(
      (b): Choice => ({ target: b.name, group: "Branches", name: b.name, title: b.subject, at: b.at }),
    ),
    ...commits.map((c): Choice => {
      const change = sizes[c.sha];
      return {
        target: c.sha,
        group: "Latest commits",
        name: shortSha(c.sha),
        title: c.subject,
        at: c.at,
        ...(change ? { change } : {}),
      };
    }),
    ...waiting.map(
      (pr): Choice => ({
        target: String(pr.number),
        group: "Waiting for your review",
        name: `#${pr.number}`,
        title: pr.title,
        at: msOf(pr.updatedAt),
      }),
    ),
  ];
}

/**
 * The choices to list for what is typed, with the letters that matched. What was typed is a choice
 * too when no row is exactly it: a tag, an older commit, or a pull request not waiting for you.
 */
export function findChoices(all: readonly Choice[], typed: string) {
  const wanted = typed.trim();
  const marks = new Map<string, number[]>();
  if (!wanted) {
    const shown = { Branches: 0, "Latest commits": 0, "Waiting for your review": 0, "As typed": 0 };
    return { list: all.filter((c) => shown[c.group]++ < FIRST[c.group]), marks };
  }
  const text = (c: Choice) => `${c.name} ${c.title}`;
  const found = fuzzyMatch(all, wanted, text, MOST_FOUND);
  for (const { item, positions } of found) {
    const start = item.name.length + 1;
    marks.set(`${item.target}|n`, positions);
    marks.set(
      `${item.target}|t`,
      positions.filter((p) => p >= start).map((p) => p - start),
    );
  }
  // Groups stay whole, in the order of their best match.
  const order = [...new Set(found.map((f) => f.item.group))];
  const list = order.flatMap((group) => found.filter((f) => f.item.group === group).map((f) => f.item));
  const isListed = list.some((c) => c.name === wanted || c.name === `#${wanted}` || c.target === wanted);
  if (!isListed) list.push({ target: wanted, group: "As typed", name: wanted, title: "", at: 0 });
  return { list, marks };
}
