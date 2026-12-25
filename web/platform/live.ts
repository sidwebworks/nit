import { AsyncRetryer } from "@tanstack/pacer/async-retryer";
import type { IntelStatus } from "./api";
import type { CodeChange, GitHubState } from "./types";

/** What moved, in the fewest words, for the bar that says the review is out of date. */
export function changeText(c: CodeChange): string {
  const parts: string[] = [];
  if (c.forcePushed) parts.push("rewritten");
  else if (c.commits) parts.push(`${c.commits} new ${c.commits === 1 ? "commit" : "commits"}`);
  if (c.baseMoved) parts.push("base moved");
  if (c.files) parts.push("files edited");
  return parts.join(" · ");
}

/**
 * What the review is behind by, now that `change` was found. One the page's review already
 * includes (it was read after) isn't news; and what GitHub has beyond the checkout stands until a
 * refresh, whatever changes in the working tree meanwhile.
 */
export function afterChange(before: CodeChange | null, change: CodeChange, included: number | null): CodeChange | null {
  if (change.seen !== null && included !== null && change.seen <= included) return before;
  if (before?.seen !== null || change.seen === null) return change;
  return {
    commits: Math.max(before.commits, change.commits),
    forcePushed: before.forcePushed || change.forcePushed,
    baseMoved: before.baseMoved || change.baseMoved,
    files: before.files || change.files,
    seen: null,
  };
}

/** What is left of `stale` once a review that includes `included` changes to the tree is on screen. */
export function afterLoad(stale: CodeChange | null, atRequest: CodeChange | null, included: number | null) {
  if (!stale || stale.seen === null || included === null) return stale;
  return stale === atRequest || stale.seen <= included ? null : stale;
}

/**
 * The comments in `after` that weren't in `before` and aren't the viewer's own: what arrived
 * while the page was open. Nothing is new against a first answer.
 */
export function newComments(before: GitHubState | null, after: GitHubState): string[] {
  if (before?.status !== "ready" || after.status !== "ready") return [];
  const known = new Set(before.threads.flatMap((t) => t.comments.map((c) => c.id)));
  return after.threads.flatMap((t) =>
    t.comments.filter((c) => !known.has(c.id) && c.author !== after.viewer).map((c) => c.id),
  );
}

/**
 * The store's change for a pushed pull-request state: the state itself, and the comments that
 * arrived marked new. Nothing else changes, so drafts being written are never touched.
 */
export function liveGitHub(
  s: { github: GitHubState | null; freshComments: Set<string> },
  github: GitHubState,
): { github: GitHubState; freshComments?: Set<string> } {
  const arrived = newComments(s.github, github);
  return arrived.length ? { github, freshComments: new Set([...s.freshComments, ...arrived]) } : { github };
}

/** The new comments left once thread `id` was looked at; null when nothing changes. */
export function afterSeeing(
  s: { github: GitHubState | null; freshComments: Set<string> },
  id: string,
): Set<string> | null {
  const thread = s.github?.status === "ready" ? s.github.threads.find((t) => t.id === id) : undefined;
  if (!thread || !thread.comments.some((c) => s.freshComments.has(c.id))) return null;
  const fresh = new Set(s.freshComments);
  for (const c of thread.comments) fresh.delete(c.id);
  return fresh;
}

/**
 * Waits while the language server for `path` starts or loads: true once it is ready, false when
 * there is none for the file, it is off, `still()` says the question is gone, or it never settles.
 */
export async function untilReady(
  path: string,
  status: (path: string) => Promise<IntelStatus>,
  still: () => boolean,
  every = 1500,
): Promise<boolean> {
  const ask = new AsyncRetryer(
    async () => {
      if (!still()) return false;
      const now = await status(path).catch(() => null);
      const id = now?.file?.provider;
      const server = now?.providers.find((p) => p.id === id && p.source === "lsp");
      if (!server || ["not-installed", "installing", "disabled", "off"].includes(server.state)) return false;
      if (server.state === "ready") return still();
      throw new Error("Still starting"); // asked again `every` ms later, 30 times at most
    },
    { maxAttempts: 30, backoff: "fixed", baseWait: every, throwOnError: false },
  );
  return (await ask.execute()) ?? false;
}
