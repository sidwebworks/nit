import { expect, test } from "bun:test";
import type { RecentReview } from "~/shared/server/nit";
import { findScopes, reviewOf, scopesOf, typedScope, widerScope } from "./ai-scopes";

const review = (id: string, web: string | null, clone: string | null) => ({ id, web, clone }) as RecentReview;
const reviews = [
  review("1", "https://github.com/Acme/Shop", "~/code/acme/shop"),
  review("2", "https://gitlab.com/acme/api", null),
  review("3", null, "~/code/notes"),
];
const said = (scopes: { kind: string; name: string }[]) => scopes.map((s) => `${s.kind} ${s.name}`);

test("reviews give their organizations, repositories and the folders they are in, each once", () => {
  expect(said(scopesOf([], reviews))).toEqual([
    "organization Acme",
    "organization gitlab.com/acme",
    "repository Acme/Shop",
    "repository gitlab.com/acme/api",
    "folder ~/code/acme/shop",
    "folder ~/code/acme",
    "folder ~/code",
    "folder ~/code/notes",
  ]);
});

test("a saved scope comes first, by its own key and the host's spelling", () => {
  const [first] = scopesOf(["github.com/acme/shop"], reviews);
  expect(first).toEqual({ key: "github.com/acme/shop", kind: "repository", name: "Acme/Shop", isSaved: true });
  expect(reviewOf("github.com/acme/shop", reviews)).toBe("1");
});

test("typing finds organizations first, and names one no review has", () => {
  const scopes = scopesOf([], reviews);
  expect(said(findScopes(scopes, "sho"))).toEqual(["repository Acme/Shop", "folder ~/code/acme/shop"]);
  expect(said(findScopes(scopes, "/Users/me/code/n"))).toEqual(["folder ~/code/notes", "folder ~/code/n"]);
  expect(said(findScopes(scopes, "vercel"))).toEqual(["organization vercel"]);
  expect(typedScope("Vercel/next.js")?.key).toBe("github.com/vercel/next.js");
  expect(typedScope("https://gitlab.com/acme/")?.key).toBe("gitlab.com/acme");
  expect(typedScope("~/work/")?.key).toBe("~/work");
  expect(typedScope("two words")).toBeNull();
});

test("a repository goes over its deepest saved folder, then its organization", () => {
  const over = (...saved: string[]) => widerScope("github.com/acme/shop", scopesOf(saved, reviews), reviews)?.name;
  expect(over("github.com/acme")).toBe("Acme");
  expect(over("github.com/acme", "~/code", "~/code/acme")).toBe("~/code/acme");
  expect(over("~/other", "github.com/acme/shop")).toBeUndefined();
});
