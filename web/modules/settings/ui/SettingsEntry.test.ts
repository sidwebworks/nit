import { expect, test } from "bun:test";
import type { RecentReview } from "~/shared/server/nit";
import { picked, repositories } from "./SettingsEntry";

const review = (id: string, repo: string | null, archived = false): RecentReview => ({
  id,
  repo,
  web: null,
  folder: `~/code/${id}`,
  root: `~/code/${id}`,
  clone: `~/code/${id}`,
  branch: "main",
  base: "origin/main",
  title: null,
  pr: null,
  reopen: null,
  drafts: 0,
  open: false,
  running: null,
  openedAt: 0,
  archived,
  rating: null,
  progress: null,
});

test("one entry a repository, its latest review, an archived one only when there's no other", () => {
  const reviews = [
    review("a2", "acme/app", true),
    review("a1", "acme/app"),
    review("b1", "acme/lib", true),
    review("c1", null),
  ];
  expect(repositories(reviews)).toEqual([
    { value: "a1", label: "acme/app" },
    { value: "c1", label: "~/code/c1" },
    { value: "b1", label: "acme/lib" },
  ]);
});

test("?repo= names a repository by any of its reviews, else the latest, else none", () => {
  const reviews = [review("a2", "acme/app"), review("b1", "acme/lib"), review("a1", "acme/app")];
  const repos = repositories(reviews);
  expect(picked(reviews, repos, "b1")).toBe("b1");
  expect(picked(reviews, repos, "a1")).toBe("a2");
  expect(picked(reviews, repos, "gone")).toBe("a2");
  expect(picked(reviews, repos)).toBe("a2");
  expect(picked([], [], "a1")).toBeNull();
});
