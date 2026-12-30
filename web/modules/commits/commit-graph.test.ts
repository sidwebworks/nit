import { expect, test } from "bun:test";
import { commitGraph, openAtFirst } from "./commit-graph";

const c = (sha: string, ...parents: string[]) => ({ sha, parents });

test("commits made one on another are one straight line down to the base", () => {
  expect(commitGraph([c("b", "a"), c("a", "main")])).toEqual({
    rows: [
      { lane: 0, past: [], into: [], out: [0] },
      { lane: 0, past: [], into: [0], out: [0] },
    ],
    lanes: 1,
    open: [0],
  });
});

test("a merged branch runs beside the branch's own line, from the merge to where it left", () => {
  const { rows, lanes, open } = commitGraph([c("m", "b", "s"), c("s", "a"), c("b", "a"), c("a", "main")]);
  expect(rows.map((r) => r.lane)).toEqual([0, 1, 0, 0]);
  expect(rows[0]?.out).toEqual([0, 1]);
  expect(rows[1]).toEqual({ lane: 1, past: [0], into: [1], out: [1] });
  expect(rows[3]?.into).toEqual([0, 1]);
  expect([lanes, open]).toEqual([2, [0]]);
});

test("the base merged in goes down to the base", () => {
  const { rows, open } = commitGraph([c("m", "a", "newer-main"), c("a", "main")]);
  expect(rows[0]?.out).toEqual([0, 1]);
  expect(rows[1]).toEqual({ lane: 0, past: [1], into: [0], out: [0] });
  expect(open).toEqual([0, 1]);
});

const file = (path: string, add: number) => ({ path, add, del: 0 });

test("500 branches side by side, 40 commits each, each keep their own lane down to the base", () => {
  const [branches, deep] = [500, 40];
  const sha = (branch: number, at: number) => `c${branch}-${at}`;
  const commits = Array.from({ length: branches * deep }, (_, i) => {
    const [at, branch] = [Math.floor(i / branches), i % branches];
    return { sha: sha(branch, at), parents: [at + 1 < deep ? sha(branch, at + 1) : "root"] };
  });
  const graph = commitGraph(commits);
  expect(graph.rows.every((row, i) => row.lane === i % branches)).toBe(true);
  expect(graph.rows.at(-1)?.past.length).toBe(branches - 1);
  expect(graph.lanes).toBe(branches);
  expect(graph.open.length).toBe(branches);
});

test("a small commit is open whole, and a big one as far as it reads without a wait", () => {
  expect([...openAtFirst([file("a", 10), file("b", 20)])]).toEqual(["a", "b"]);
  expect([...openAtFirst([file("a", 10), file("b", 900), file("c", 1)])]).toEqual(["a"]);
});
