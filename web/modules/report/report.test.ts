import { expect, test } from "bun:test";
import { msOf } from "~/shared/lib/date";
import { Refused, rememberAsked } from "~/shared/server/answers";
import {
  asSentence,
  browserName,
  detailsText,
  factsOf,
  issueUrl,
  pageName,
  problemOf,
  reportText,
  withoutHome,
} from "./report";

const system = { version: "1.19.1", os: "macOS 26.3", arch: "aarch64" };
const agent = "Mozilla/5.0 (Macintosh) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const at = msOf("2026-12-25T10:00:00.123Z");

test("a report names what failed, where it runs and when, and nothing about your code", () => {
  const error = new Refused("couldn't read /Users/ann/shop/src/pay.ts", "GET /api/file", 500);
  const problem = problemOf(error, "/r/5e79dd913d41/", at);
  const facts = factsOf(problem, system, agent);
  expect(facts).toEqual([
    ["Error", "couldn't read ~/shop/src/pay.ts"],
    ["Request", "GET /api/file → 500"],
    ["Page", "Review"],
    ["Time", "2026-12-25T10:00:00Z"],
    ["nit", "1.19.1"],
    ["System", "macOS 26.3 (arm64)"],
    ["Browser", "Chrome 143"],
  ]);
  expect(problem.stack).toBeNull();
  expect(detailsText(facts, null)).toContain("nit      1.19.1");
});

test("a request nothing answered says what was asked", () => {
  const error = new TypeError("Failed to fetch");
  rememberAsked(error, "GET /api/launchpad");
  expect(factsOf(problemOf(error, "/", at), null, agent).slice(0, 2)).toEqual([
    ["Error", "TypeError: Failed to fetch"],
    ["Request", "GET /api/launchpad → no answer"],
  ]);
});

test("where the page broke is kept without the address nit is at", () => {
  const error = new Error("x is undefined");
  error.stack = "Error: x is undefined\n    at Row (http://nit.localhost:5486/assets/App-a1.js:3:14)\n    at div";
  expect(problemOf(error, "/", at).stack).toBe("at Row (/assets/App-a1.js:3:14)\nat div");
});

test("the issue is GitHub's bug form, filled in", () => {
  const url = new URL(
    issueUrl({ what: "The list is empty\nafter a refresh", details: "nit  1.19.1", system, problem: null }),
  );
  expect(url.origin + url.pathname).toBe("https://github.com/sidwebworks/nit/issues/new");
  expect(Object.fromEntries(url.searchParams)).toEqual({
    template: "bug.yml",
    title: "The list is empty",
    what: "The list is empty\nafter a refresh",
    version: "1.19.1",
    os: "macOS 26.3 (arm64)",
    log: "nit  1.19.1",
  });
});

test("details too long for an address are cut there, and whole when copied", () => {
  const report = { what: "", details: Array(900).fill("→ a line of nit's log").join("\n"), system, problem: null };
  const url = issueUrl(report);
  expect(url.length).toBeLessThan(8_000);
  expect(new URL(url).searchParams.get("log")).toContain("cut to fit");
  expect(reportText(report)).toContain(report.details);
});

test("pages, browsers and home folders by name", () => {
  expect(["/", "/settings", "/r/a/", "/github.com/acme/shop/pull/7", "/x"].map(pageName)).toEqual([
    "Home",
    "Settings",
    "Review",
    "Pull request link",
    "Unknown address",
  ]);
  expect(browserName("Mozilla/5.0 (X11; Linux x86_64; rv:145.0) Gecko/20100101 Firefox/145.0")).toBe("Firefox 145");
  expect(
    browserName("Mozilla/5.0 (Macintosh) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Safari/605.1.15"),
  ).toBe("Safari 26.1");
  expect(withoutHome("/home/ann/shop and /Users/ann")).toBe("~/shop and ~");
  expect(withoutHome("C:\\Users\\ann\\shop and C:/Users/ann/x")).toBe("~\\shop and ~/x");
  expect(withoutHome("/private/var/folders/ab/cdef123/T/nit/x.log and /var/folders/ab/cdef123/T/y")).toBe(
    "~/nit/x.log and ~/y",
  );
});

test("a reason reads as a sentence", () => {
  expect(asSentence("couldn't read it")).toBe("Couldn't read it.");
  expect(asSentence("nit has no key.")).toBe("nit has no key.");
});
