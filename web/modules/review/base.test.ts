import { expect, test } from "bun:test";
import type { GitHubState } from "~/shared/server/github";
import type { Bases } from "~/shared/server/nit";
import type { State } from "~/shared/state/state";
import { baseChoices, baseLabel, otherThanPullRequest, tabTitle } from "./base";

const bases: Bases = {
  base: "origin/release",
  pullRequest: null,
  default: "origin/main",
  used: ["origin/release", "HEAD", "origin/main"],
  branches: ["feature/a", "origin/release", "origin/main"].map((name) => ({
    name,
    subject: `Last on ${name}`,
    at: 1,
    merged: false,
  })),
};
const github = (base: string, mergeBase: string | null) =>
  ({ status: "ready", pr: { number: 7, base, mergeBase } }) as unknown as GitHubState;

test("each base is offered once, the likeliest first", () => {
  expect(baseChoices(bases, null).map((c) => [c.base, c.group])).toEqual([
    ["origin/main", "Suggested"],
    ["HEAD", "Suggested"],
    ["origin/release", "Compared before"],
    ["feature/a", "Branches"],
  ]);
});

test("a pull request's own base comes first, as GitHub names it or as the review was opened", () => {
  const first = (b: Bases, gh: GitHubState | null) => baseChoices(b, gh)[0];
  expect(first(bases, github("origin/next", "x"))).toEqual({
    base: "origin/next",
    group: "Suggested",
    note: "the pull request's base",
  });
  expect(first({ ...bases, pullRequest: "origin/v2" }, github("origin/next", "x"))?.base).toBe("origin/v2");
});

test("a review is on another base than its pull request by where the diffs start, not by name", () => {
  const on = (mergeBase: string, gh: GitHubState | null) =>
    otherThanPullRequest({ data: { base: "main", mergeBase }, github: gh } as unknown as State);
  expect(on("aaa", github("origin/main", "aaa"))).toBeNull();
  expect(on("bbb", github("origin/main", "aaa"))).toBe("origin/main");
  // Its base was never fetched here, or there is no pull request: nothing to say.
  expect(on("bbb", github("origin/main", null))).toBeNull();
  expect(on("bbb", null)).toBeNull();
});

test("a base is named for a reader", () => {
  expect(baseLabel("HEAD")).toBe("uncommitted changes");
  expect(baseLabel("0123456789012345678901234567890123456789")).toBe("0123456");
  expect(baseLabel("origin/main")).toBe("origin/main");
});

test("a tab is titled by its pull request, or by its branch and base", () => {
  const data = { repo: "/Users/me/code/shop-fix-tax", branch: "fix/tax", base: "origin/main" };
  expect(tabTitle(null, null)).toBe("nit");
  expect(tabTitle(data, null)).toBe("fix/tax → origin/main · shop-fix-tax");
  expect(tabTitle({ ...data, base: "HEAD" }, null)).toBe("fix/tax → uncommitted changes · shop-fix-tax");
  const pr = { number: 2139, title: "Send part files", url: "https://github.com/acme/shop/pull/2139" };
  expect(tabTitle(data, pr)).toBe("#2139 Send part files · shop");
});
