import type { Stale } from "~/shared/server/types";
import type { Draft } from "~/shared/server/wire";
import { type State, threadOf } from "~/shared/state/state";

/** One answer of your coding agent's: the comment it is under, and its place among the replies. */
export type AnswerAt = { id: string; at: number };

/**
 * What your coding agent changed that you haven't looked at yet: its answers, each with the files
 * it changed. The review is brought up to them as they come (`loading`, then `in`), unless you are
 * writing: then they wait until you're done (`waiting`).
 */
export type AgentNews = { answers: (AnswerAt & { paths: string[] })[]; state: "waiting" | "loading" | "in" };

/** The answers in `after`, with changes, that the page doesn't have yet. */
export function newAnswers(before: Draft[], after: Draft[]): AgentNews["answers"] {
  const known = new Map(before.map((d) => [d.id, d.replies?.length ?? 0]));
  return after.flatMap((d) =>
    (d.replies ?? []).flatMap((r, at) =>
      at >= (known.get(d.id) ?? 0) && r.from === "agent" && r.files?.length && r.after
        ? [{ id: d.id, at, paths: r.files.map((f) => f.path) }]
        : [],
    ),
  );
}

/** You are writing something on the code: a comment, a suggestion, an answer, a question. It stays put under you. */
export const isWriting = (s: Pick<State, "editing" | "answering" | "suggesting" | "asking">) =>
  s.editing !== null || s.answering !== null || s.suggesting !== null || s.asking !== null;

/** The answers whose comment is still there: a resolved one takes its news with it. */
export const answersOf = (s: Pick<State, "agentNews" | "drafts">) =>
  s.agentNews?.answers.filter((a) => s.drafts.some((d) => d.id === a.id)) ?? [];

const newsFor = new WeakMap<AgentNews, { drafts: Draft[]; paths: ReadonlySet<string> }>();
/** The files your agent changed that you haven't looked at: worked out once per news and drafts, as each file row asks. */
function newsPathSet(s: Pick<State, "agentNews" | "drafts">): ReadonlySet<string> {
  if (!s.agentNews) return new Set();
  const known = newsFor.get(s.agentNews);
  if (known?.drafts === s.drafts) return known.paths;
  const paths = new Set(answersOf(s).flatMap((a) => a.paths));
  newsFor.set(s.agentNews, { drafts: s.drafts, paths });
  return paths;
}

/** The files your agent changed that you haven't looked at, each once. */
export const newsPaths = (s: Pick<State, "agentNews" | "drafts">) => [...newsPathSet(s)];

/** Your agent changed the file at `path`, and you haven't looked at that yet. */
export const hasNewsAt = (s: Pick<State, "agentNews" | "drafts">, path: string) => newsPathSet(s).has(path);

/** What is left of the news once you looked at these answers. */
export function afterLooking(news: AgentNews | null, looked: AnswerAt[]): AgentNews | null {
  const answers = news?.answers.filter((a) => !looked.some((l) => l.id === a.id && l.at === a.at)) ?? [];
  return news && answers.length ? { ...news, answers } : null;
}

const byAgent = (stale: Stale) => stale.agent.length > 0;

/**
 * what the card at the foot says, one thing at a time:
 * - `waiting`: your agent answered while you write; its changes come in when you're done.
 * - `stale`: the code moved, and not by your agent on your comments. Yours to refresh.
 * - `changed`: your agent's changes are in, and you haven't looked at them.
 * - `working`: your agent is changing the code now; it comes in with its answer.
 */
export function barOf(
  s: Pick<State, "stale" | "desk" | "agentNews" | "drafts">,
): "waiting" | "stale" | "changed" | "working" | null {
  const news = answersOf(s).length > 0;
  if (news && s.agentNews?.state === "waiting") return "waiting";
  // What made the review stale is on its way in: no Refresh flashes up meanwhile.
  if (news && s.agentNews?.state === "loading") return "changed";
  const working = !!s.stale && byAgent(s.stale) && s.desk.working.length > 0;
  if (s.stale && !working) return "stale";
  if (news) return "changed";
  return working ? "working" : null;
}

/** R answers the thread in focus on the diff, so nothing else is offered under it meanwhile. */
export const isReplyKey = (s: Pick<State, "focused" | "drafts" | "github" | "view" | "browse">) =>
  s.focused !== null &&
  s.view === "review" &&
  !s.browse &&
  (s.drafts.some((d) => d.id === s.focused && d.replies?.at(-1)?.from === "agent") || !!threadOf(s, s.focused));
