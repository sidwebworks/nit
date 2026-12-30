import { expect, test } from "bun:test";
import type { GitHubState, Thread } from "~/shared/server/github";
import type { Stale } from "~/shared/server/types";
import type { Draft } from "~/shared/server/wire";
import {
  afterChange,
  afterLoad,
  afterSeeing,
  changeText,
  type DraftsAtLoad,
  liveGitHub,
  mergedDrafts,
  mergedViewed,
  newComments,
} from "./live";

const comment = (id: string, author = "ana") => ({ id, author, avatar: null, body: "", createdAt: "", url: "" });
const thread = (id: string, ids: [string, string?][]): Thread => ({
  id,
  path: "a.ts",
  side: "additions",
  line: 1,
  startLine: null,
  subject: "line",
  resolved: false,
  outdated: false,
  comments: ids.map(([c, a]) => comment(c, a)),
});
const ready = (threads: Thread[]) => ({ status: "ready", viewer: "me", threads }) as unknown as GitHubState;

test("a reply and a new thread from someone else are new; yours and what was there aren't", () => {
  const before = ready([thread("t1", [["c1"]])]);
  const after = ready([thread("t1", [["c1"], ["c2"], ["c3", "me"]]), thread("t2", [["c4"]])]);
  expect(newComments(before, after)).toEqual(["c2", "c4"]);
});

test("nothing is new against the first answer or an unavailable one", () => {
  const after = ready([thread("t1", [["c1"]])]);
  expect(newComments(null, after)).toEqual([]);
  expect(newComments({ status: "unavailable", reason: "x", signedOut: false, unanswered: false }, after)).toEqual([]);
});

test("the out-of-date bar names what moved", () => {
  const c = { commits: 0, forcePushed: false, baseMoved: false, files: false, agent: [], seen: 1 };
  expect(changeText({ ...c, commits: 1, baseMoved: true })).toBe("1 new commit · base moved");
  expect(changeText({ ...c, commits: 3 })).toBe("3 new commits");
  expect(changeText({ ...c, commits: 2, forcePushed: true })).toBe("rewritten");
  expect(changeText({ ...c, files: true })).toBe("files edited");
});

test("a comment pushed between two states is new until its thread is looked at, and nothing else changes", () => {
  const s = { github: ready([thread("t1", [["c1"]])]), freshComments: new Set<string>() };
  const change = liveGitHub(s, ready([thread("t1", [["c1"], ["c2"]])]));
  // Only the pull request and the new marks: a draft being written is never part of it.
  expect(Object.keys(change).sort()).toEqual(["freshComments", "github"]);
  expect([...(change.freshComments ?? [])]).toEqual(["c2"]);
  const seen = afterSeeing({ github: change.github, freshComments: change.freshComments ?? new Set() }, "t1");
  expect(seen?.size).toBe(0);
  expect(afterSeeing({ github: change.github, freshComments: new Set() }, "t1")).toBeNull();
});

test("a change the review on screen already includes isn't news, and one found after it is", () => {
  const edited = (seen: number): Stale => ({
    commits: 0,
    forcePushed: false,
    baseMoved: false,
    files: true,
    agent: [],
    seen,
  });
  expect(afterChange(null, edited(5), 5)).toBeNull();
  expect(afterChange(null, edited(6), 5)).toEqual(edited(6));
  // A review of another branch than the one checked out includes nothing it can count.
  expect(afterChange(null, edited(5), null)).toEqual(edited(5));
});

test("a load clears what it includes, and leaves what came after it, or is only on GitHub", () => {
  const edited = (seen: number | null): Stale => ({
    commits: 0,
    forcePushed: false,
    baseMoved: true,
    files: false,
    agent: [],
    seen,
  });
  const known = edited(9);
  expect(afterLoad(known, known, 3)).toBeNull(); // known before the load was asked for
  expect(afterLoad(edited(3), null, 3)).toBeNull();
  expect(afterLoad(edited(4), null, 3)).toEqual(edited(4));
  expect(afterLoad(edited(null), null, 3)).toEqual(edited(null));
  expect(afterLoad(known, known, null)).toBe(known); // another branch is checked out
});

test("a push to the pull request stays said when a file is edited after it", () => {
  const pushed: Stale = { commits: 2, forcePushed: false, baseMoved: false, files: false, agent: [], seen: null };
  const edited: Stale = { commits: 0, forcePushed: false, baseMoved: false, files: true, agent: [], seen: 7 };
  expect(afterChange(pushed, edited, 3)).toEqual({ ...pushed, files: true });
});

const draft = (id: string, updatedAt: number, body = id) =>
  ({
    id,
    path: "a.ts",
    side: "additions",
    start: 1,
    end: 1,
    body,
    suggestion: null,
    anchor: [],
    replyTo: null,
    proposal: null,
    replies: [],
    createdAt: 0,
    updatedAt,
  }) as Draft;
const atLoad = (over: Partial<DraftsAtLoad> = {}): DraftsAtLoad => ({
  unsaved: new Set(),
  deleted: new Set(),
  requestedAt: 100,
  editing: null,
  suggesting: null,
  ...over,
});

test("the newer copy of a draft wins, and the server's thread with your agent always does", () => {
  const reply = { from: "agent", body: "done", at: 0 } as unknown as NonNullable<Draft["replies"]>[number];
  const server = [{ ...draft("a", 50, "old"), replies: [reply] }, draft("b", 60, "server")];
  const merged = mergedDrafts(server, [draft("a", 70, "mine"), draft("b", 40, "stale")], atLoad());
  expect(merged.map((d) => d.body)).toEqual(["mine", "server"]);
  expect(merged[0]?.replies).toEqual([reply]);
  // Unsaved, yours wins even when older.
  expect(
    mergedDrafts([draft("b", 60, "server")], [draft("b", 40, "typing")], atLoad({ unsaved: new Set(["b"]) }))[0]?.body,
  ).toBe("typing");
});

test("a draft deleted on its way to the server stays gone", () => {
  expect(mergedDrafts([draft("a", 50)], [], atLoad({ deleted: new Set(["a"]) }))).toEqual([]);
});

test("a draft the server doesn't list is kept only while it is yours to finish", () => {
  const local = [draft("old", 10), draft("new", 100), draft("unsaved", 10), draft("open", 10), draft("typed", 10)];
  const kept = mergedDrafts([], local, atLoad({ unsaved: new Set(["unsaved"]), editing: "open", suggesting: "typed" }));
  expect(kept.map((d) => d.id)).toEqual(["new", "unsaved", "open", "typed"]);
});

test("files marked or unmarked after the load was asked for keep the mark you gave them", () => {
  const server = { viewed: ["a.ts", "b.ts"], changedSinceViewed: ["c.ts"] };
  const atRequest = new Set(["a.ts", "b.ts"]);
  const now = new Set(["a.ts", "c.ts"]); // b unmarked, c marked meanwhile
  const { viewed, changedSinceViewed } = mergedViewed(server, atRequest, now);
  expect([...viewed].toSorted()).toEqual(["a.ts", "c.ts"]);
  expect([...changedSinceViewed]).toEqual([]);
});
