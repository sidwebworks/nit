import { useSuspenseQuery } from "@tanstack/react-query";
import { useState } from "react";
import { baseLabel, UNCOMMITTED } from "~/modules/review/base";
import type { Kept } from "~/shared/lib/storage";
import type { RecentReview, Waiting, WaitingPullRequest } from "~/shared/server/nit";
import { keptQuery } from "~/shared/server/query";

/** `~/code/shop` for a folder under the home directory; the path as it is otherwise. */
export const short = (path: string) => path.replace(/^\/(Users|home)\/[^/]+/, "~");

/** What a review compares its branch with, when it isn't the main one: nearly every review's, so it says nothing. */
export function against(base: string): string | null {
  if (base === UNCOMMITTED) return "uncommitted";
  const name = baseLabel(base);
  if (/^(origin\/)?(main|master)$/.test(name)) return null;
  return /^[0-9a-f]{7,40}$/.test(name) ? `since ${name}` : `→ ${name}`;
}

/** One thing the Launchpad can open: a review nit remembers, or a pull request waiting for you. */
export type Entry =
  | { kind: "review"; key: string; group: string; repo: string; text: string; review: RecentReview; older?: number }
  | { kind: "waiting"; key: string; group: string; repo: string; text: string; pr: WaitingPullRequest };

const WAITING = "Waiting for your review";
/** Once you review, GitHub drops the request: these are the ones whose code moved after that. */
const CHANGED = "Changed since your review";
const OPEN = "Open now";
const EARLIER = "Earlier";
const ARCHIVED = "Archived";

/** The places in the sidebar over the repositories, and the groups each holds. */
const QUEUES = { review: [WAITING, CHANGED], open: [OPEN], earlier: [EARLIER], archived: [ARCHIVED] };
export type Queue = keyof typeof QUEUES;
export const isQueue = (name: unknown): name is Queue => typeof name === "string" && name in QUEUES;
/** What the list is narrowed to: one queue or one repository, or neither for everything not archived. */
export type Place = { show?: Queue; repo?: string };

export function isIn(e: Entry, { show, repo }: Place): boolean {
  if (show) return QUEUES[show].includes(e.group);
  return e.group !== ARCHIVED && (!repo || e.repo === repo);
}

/** Every repository on the list with how many of its rows it has, by name; its owner is said only to tell two apart. */
export function repositoriesOf(all: Entry[]): { repo: string; name: string; total: number }[] {
  const totals = new Map<string, number>();
  for (const e of all) if (isIn(e, {})) totals.set(e.repo, (totals.get(e.repo) ?? 0) + 1);
  const last = (repo: string) => repo.split("/").at(-1) ?? repo;
  const repos = [...totals.keys()];
  return repos
    .map((repo) => ({
      repo,
      name: repos.filter((r) => last(r) === last(repo)).length > 1 ? repo : last(repo),
      total: totals.get(repo) ?? 0,
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** What a repository is called on the list. */
export const repoName = (repo: string, all: Entry[]) => repositoriesOf(all).find((r) => r.repo === repo)?.name ?? repo;

/** How you last reviewed one of those, in the words of its row. */
export const REVIEWED: Record<string, string> = {
  APPROVED: "you approved",
  CHANGES_REQUESTED: "you requested changes",
  COMMENTED: "you commented",
};

/** The branch a review is of: its other reviews compare the same work with something else. */
export const branchOf = (r: RecentReview) => `${r.root} ${r.branch}`;

/**
 * The list with each branch once among the earlier reviews: the newest, which says how many
 * `older` ones it stands for. Those of an `unfolded` branch follow it.
 */
export function fold(all: Entry[], unfolded: ReadonlySet<string>): Entry[] {
  const heads = new Map<string, { head: Entry & { kind: "review" }; older: Entry[] }>();
  const out: Entry[][] = [];
  for (const e of all) {
    if (e.kind !== "review" || e.group !== EARLIER) {
      out.push([e]);
      continue;
    }
    const branch = branchOf(e.review);
    const seen = heads.get(branch);
    if (seen) {
      seen.older.push(e);
      continue;
    }
    const head = { ...e };
    const older: Entry[] = [];
    heads.set(branch, { head, older });
    out.push([head], older);
  }
  for (const [branch, { head, older }] of heads) {
    if (older.length) head.older = older.length;
    if (!unfolded.has(branch)) older.length = 0;
  }
  return out.flat();
}

export function entries(reviews: RecentReview[], prs: WaitingPullRequest[], changed: WaitingPullRequest[]): Entry[] {
  const listed = (group: string, of: WaitingPullRequest[]) =>
    of.map(
      (pr): Entry => ({
        kind: "waiting",
        key: pr.url,
        group,
        repo: pr.repo,
        text: `${pr.title} ${pr.repo} ${pr.number} ${pr.author}`.toLowerCase(),
        pr,
      }),
    );
  const waiting = [...listed(WAITING, prs), ...listed(CHANGED, changed)];
  // A pull request waiting for you is one row, whether its review is open or not.
  const above = new Set([...prs, ...changed].map((pr) => pr.review));
  // What's running, then what's open in a tab, then the most recent: the order you'd reach for them.
  const rank = (r: RecentReview) => (r.archived ? 3 : r.running ? 0 : r.open ? 1 : 2);
  const recent = reviews
    .filter((r) => !above.has(r.id))
    .sort((a, b) => rank(a) - rank(b) || b.openedAt - a.openedAt)
    .map(
      (r): Entry => ({
        kind: "review",
        key: r.id,
        group: r.archived ? ARCHIVED : r.running || r.open ? OPEN : EARLIER,
        repo: r.repo ?? r.folder,
        text: `${r.title ?? ""} ${r.branch} ${r.base} ${r.repo ?? r.folder} ${r.pr ?? ""}`.toLowerCase(),
        review: r,
      }),
    );
  return [...waiting, ...recent];
}

/** What a row says of its review's change. */
const change = (r: RecentReview) => JSON.stringify([r.progress, r.rating]);
const urls = (found: Waiting | undefined) => [...(found?.pullRequests ?? []), ...(found?.changed ?? [])];

/** How much of the list is another than before: rows that say something new, and new pull requests. */
export function changes(
  before: { reviews: RecentReview[]; waiting: Waiting | undefined },
  after: { reviews: RecentReview[]; waiting: Waiting | undefined },
) {
  const was = new Map(before.reviews.map((r) => [r.id, change(r)]));
  const had = new Set(urls(before.waiting).map((pr) => pr.url));
  return (
    after.reviews.filter((r) => was.get(r.id) !== change(r)).length +
    urls(after.waiting).filter((pr) => !had.has(pr.url)).length
  );
}

/** How you keep the home: the repositories you archived, whether their list is folded, and the groups you closed. */
export type HomeChoices = { archived: string[]; folded: boolean; closed: string[] };

const KEY = "nit.home";
const NONE: HomeChoices = { archived: [], folded: false, closed: [] };

/** What was kept, or nothing where it can't be read: storage turned off, or another version's shape. */
export function readChoices(storage: Pick<Kept, "read">): HomeChoices {
  try {
    const kept = JSON.parse(storage.read(KEY) ?? "null") as Partial<HomeChoices> | null;
    const names = (of: unknown) => (Array.isArray(of) ? of.filter((name) => typeof name === "string") : []);
    return { archived: names(kept?.archived), folded: kept?.folded === true, closed: names(kept?.closed) };
  } catch {
    return NONE;
  }
}

/** Those choices, kept in this browser. A change starts from what is kept now: another tab may have made one. */
export function useHomeChoices() {
  const { data: kept } = useSuspenseQuery(keptQuery);
  const [choices, setChoices] = useState(() => readChoices(kept));
  const change = (make: (now: HomeChoices) => Partial<HomeChoices>) => {
    const now = readChoices(kept);
    const next = { ...now, ...make(now) };
    kept.keep(KEY, JSON.stringify(next));
    setChoices(next);
  };
  return {
    ...choices,
    setArchived: (repo: string, isArchived: boolean) =>
      change(({ archived }) => ({ archived: [...archived.filter((r) => r !== repo), ...(isArchived ? [repo] : [])] })),
    bringAllBack: () => change(() => ({ archived: [] })),
    setFolded: (folded: boolean) => change(() => ({ folded })),
    toggleGroup: (group: string) =>
      change(({ closed }) => ({
        closed: closed.includes(group) ? closed.filter((name) => name !== group) : [...closed, group],
      })),
  };
}
