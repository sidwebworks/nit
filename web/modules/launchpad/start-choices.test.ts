import { expect, test } from "bun:test";
import type { Bases, WaitingPullRequest } from "~/shared/server/nit";
import type { Commit } from "~/shared/server/repo";
import { findChoices, startChoices } from "./start-choices";

const bases: Bases = {
  base: "main",
  pullRequest: null,
  default: "origin/main",
  used: [],
  branches: ["fix/tax", "origin/fix/tax", "origin/main", "origin/spike", "main"].map((name) => ({
    name,
    subject: `Last on ${name}`,
    at: 5,
    merged: name === "origin/main" || name === "main",
  })),
};
const shaOf = (i: number) => `${i}`.repeat(40);
const commits = Array.from({ length: 9 }, (_, i) => ({
  sha: shaOf(i),
  subject: i === 8 ? "Round the total" : `Step ${i}`,
  at: i,
})) as unknown as Commit[];
const waiting = [{ number: 12, title: "Refunds", updatedAt: "2026-12-25T00:00:00Z" }] as WaitingPullRequest[];
const all = startChoices(bases, commits, { [shaOf(0)]: { add: 1, del: 0, files: [] } }, waiting);

test("a branch is listed once, and one with nothing to review not at all", () => {
  expect(all.filter((c) => c.group === "Branches").map((c) => c.name)).toEqual(["fix/tax", "origin/spike"]);
});

test("nothing typed lists the first few of every group", () => {
  const { list } = findChoices(all, " ");
  expect(list.map((c) => c.name)).toEqual([
    ...["fix/tax", "origin/spike"],
    ...["0000000", "1111111", "2222222", "3333333", "4444444"],
    "#12",
  ]);
});

test("a commit says how much it changed once that is read", () => {
  const latest = all.filter((c) => c.group === "Latest commits");
  expect(latest.slice(0, 2).map((c) => c.change)).toMatchObject([{ add: 1, del: 0 }, undefined]);
});

test("typing finds past the first few, by name or by what it says", () => {
  const { list, marks } = findChoices(all, "Round");
  expect(list.map((c) => [c.group, c.name])).toEqual([
    ["Latest commits", "8888888"],
    ["As typed", "Round"],
  ]);
  expect(marks.get(`${list[0]?.target}|t`)?.toSorted((a, b) => a - b)).toEqual([0, 1, 2, 3, 4]);
});

test("what is typed is a choice of its own, unless a row is exactly it", () => {
  expect(findChoices(all, "v1.2.0").list.map((c) => c.target)).toEqual(["v1.2.0"]);
  const typed = (text: string) => findChoices(all, text).list.filter((c) => c.group === "As typed").length;
  expect([typed("fix/tax"), typed("12"), typed("#12"), typed("fix/ta")]).toEqual([0, 0, 0, 1]);
});
