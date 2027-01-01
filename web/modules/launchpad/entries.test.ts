import { expect, test } from "bun:test";
import type { RecentReview, WaitingPullRequest } from "~/shared/server/nit";
import { against, entries, fold, isIn, readChoices, repositoriesOf } from "./entries";

const review = (id: string, more: Partial<RecentReview> = {}) =>
  ({ id, branch: id, base: "main", folder: "shop", root: "/Users/ann/shop", openedAt: 1, ...more }) as RecentReview;
const pull = (number: number, more: Partial<WaitingPullRequest> = {}) =>
  ({
    number,
    title: `#${number}`,
    repo: "acme/shop",
    author: "ann",
    url: `u/${number}`,
    ...more,
  }) as WaitingPullRequest;
const listed = (all: ReturnType<typeof entries>) => all.map((e) => `${e.group}: ${e.key}`);

test("what waits for you comes first, then what is open, then the most recent", () => {
  const reviews = [review("old"), review("new", { openedAt: 2 }), review("tab", { open: true })];
  expect(listed(entries(reviews, [pull(1)], []))).toEqual([
    "Waiting for your review: u/1",
    "Open now: tab",
    "Earlier: new",
    "Earlier: old",
  ]);
});

test("a pull request that waits for you is listed once, though its review is open", () => {
  const reviews = [review("r1", { open: true }), review("r2")];
  expect(listed(entries(reviews, [pull(1, { review: "r1" })], []))).toEqual([
    "Waiting for your review: u/1",
    "Earlier: r2",
  ]);
});

test("the earlier reviews of a branch fold under its newest, and unfold after it", () => {
  const of = (id: string, openedAt: number, more = {}) => review(id, { branch: "feat", openedAt, ...more });
  const all = entries([of("a", 9), of("b", 8), review("x", { openedAt: 7 }), of("c", 6)], [], []);

  const folded = fold(all, new Set());
  expect(folded.map((e) => e.key)).toEqual(["a", "x"]);
  expect(folded[0]).toHaveProperty("older", 2);
  expect(folded[1]).not.toHaveProperty("older");

  expect(fold(all, new Set(["/Users/ann/shop feat"])).map((e) => e.key)).toEqual(["a", "b", "c", "x"]);
});

test("a branch open now is never folded away, nor one of the same name in another folder", () => {
  const all = entries(
    [
      review("tab", { branch: "feat", open: true }),
      review("b", { branch: "feat" }),
      review("c", { branch: "feat", root: "/Users/ann/other" }),
    ],
    [],
    [],
  );
  expect(fold(all, new Set()).map((e) => e.key)).toEqual(["tab", "b", "c"]);
});

test("a base is said only when it isn't the main branch", () => {
  expect([against("main"), against("origin/main"), against("origin/master")]).toEqual([null, null, null]);
  expect(against("release-2")).toBe("→ release-2");
  expect(against("dae70c7")).toBe("since dae70c7");
  expect(against("HEAD")).toBe("uncommitted");
});

test("a place holds its queue or its repository, and archived reviews are only in their own", () => {
  const reviews = [
    review("tab", { open: true }),
    review("old", { repo: "acme/api" }),
    review("gone", { archived: true }),
  ];
  const all = entries(reviews, [pull(1)], [pull(2)]);
  const keys = (place: Parameters<typeof isIn>[1]) => all.filter((e) => isIn(e, place)).map((e) => e.key);

  expect(keys({})).toEqual(["u/1", "u/2", "tab", "old"]);
  expect(keys({ show: "review" })).toEqual(["u/1", "u/2"]);
  expect(keys({ show: "open" })).toEqual(["tab"]);
  expect(keys({ show: "archived" })).toEqual(["gone"]);
  expect(keys({ repo: "acme/api" })).toEqual(["old"]);
});

test("repositories are listed by name, with the owner only where two share one", () => {
  const all = entries(
    [review("a", { repo: "acme/web" }), review("b", { repo: "acme/api" }), review("c", { repo: "other/api" })],
    [pull(1, { repo: "acme/web" })],
    [],
  );
  expect(repositoriesOf(all).map((r) => `${r.name} ${r.total}`)).toEqual(["acme/api 1", "other/api 1", "web 2"]);
});

const kept = (text: string | null) => readChoices({ read: () => text });

test("the repositories you archived are read back, and anything else kept there is as if nothing was", () => {
  expect(kept('{"archived":["acme/nit"],"folded":true}')).toEqual({ archived: ["acme/nit"], folded: true, closed: [] });
  for (const text of [null, "", "{", "7", '{"archived":"acme/nit"}'])
    expect(kept(text)).toEqual({ archived: [], folded: false, closed: [] });
  expect(kept('{"archived":["acme/nit",3]}').archived).toEqual(["acme/nit"]);
});
