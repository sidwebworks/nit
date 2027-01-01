import { writeFileSync } from "node:fs";
import { test as base, expect, type Page, type Route } from "@playwright/test";
import { type FakeGitHub, startGitHub } from "./github.ts";
import { makeRepo, type Nit, type Repo, startNit } from "./nit.ts";

export { expect };

/** `count` numbered lines of text, "line 1" to "line N" unless `line` says otherwise. */
export function lines(count: number, line = (n: number) => `line ${n}`) {
  return `${Array.from({ length: count }, (_, i) => line(i + 1)).join("\n")}\n`;
}

/** A file or folder in the file list, by its own name: the row's full name says its counts and status too. */
/** Settings → Languages for the review's own repository, over the default for every one. */
export async function forThisRepository(page: Page) {
  await page.getByRole("combobox", { name: "Repository", exact: true }).click();
  await page.getByRole("option").nth(1).click();
}

export function fileRow(page: Page, name: string) {
  return page.getByRole("treeitem", { name: new RegExp(`^${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(,|$)`) });
}

/** Line `n` on the diff's new side: its code, or its number in the gutter. */
export function newLine(page: Page, n: number, part: "code" | "number" = "code") {
  const cell = part === "code" ? `[data-line="${n}"]` : `[data-column-number="${n}"]`;
  return page.locator(`[data-additions] ${cell}`);
}

/** Answers the page's `method` requests to `url` with `handle`; the others go on as they were. */
export const onRequest = (page: Page, method: string, url: string | RegExp, handle: (route: Route) => Promise<void>) =>
  page.route(url, (route) => (route.request().method() === method ? handle(route) : route.fallback()));

/** A refusal as nit's server sends it (`application/problem+json`), for `route.fulfill`. */
export const problem = (status: number, detail: string, code: string, isTransient = false) => ({
  status,
  contentType: "application/problem+json",
  body: JSON.stringify({ type: `urn:nit:problem:${code}`, title: "Refused", status, detail, code, isTransient }),
});

export interface Shop {
  /**
   * A repository (`main` with `base`, `feat` on top with `feat`, checked out) whose branch is
   * GitHub's pull request #7, at the commit `feat` is on now.
   */
  repo(base: Record<string, string>, feat: Record<string, string>): Repo;
  /** Opens the review of `repo` against main, signed in, once the page has read it. */
  review(repo: Repo): Promise<void>;
  /** `repo` and `review` in one. */
  open(base: Record<string, string>, feat: Record<string, string>): Promise<Repo>;
  /** Brings the review up to the code after a commit, with the button the page offers. */
  refresh(): Promise<void>;
}

/** Playwright's `test`: a nit and a GitHub for each worker, a repository and nit's first settings for each test. */
export const test = base.extend<{ shop: Shop }, { github: FakeGitHub; nit: Nit }>({
  github: [
    // biome-ignore lint/correctness/noEmptyPattern: Playwright reads a fixture's needs from its first parameter, and this one has none
    async ({}, use) => {
      const github = await startGitHub();
      await use(github);
      await github.close();
    },
    { scope: "worker" },
  ],
  nit: [
    async ({ github }, use) => {
      const nit = await startNit(github.url);
      await use(nit);
      nit.stop();
    },
    { scope: "worker" },
  ],
  shop: async ({ nit, github, page }, use, testInfo) => {
    nit.reset();
    const made: Repo[] = [];
    const shop: Shop = {
      repo(baseFiles, featFiles) {
        const repo = makeRepo(baseFiles, featFiles);
        made.push(repo);
        github.reset(repo.git("rev-parse", "HEAD"), repo.git("rev-parse", "main"));
        return repo;
      },
      async review(repo) {
        await page.goto(nit.review(repo));
        await expect(page.getByRole("navigation", { name: "File path" })).toBeVisible();
      },
      async open(baseFiles, featFiles) {
        const repo = shop.repo(baseFiles, featFiles);
        await shop.review(repo);
        return repo;
      },
      async refresh() {
        const refresh = page.getByRole("button", { name: "Refresh r" });
        await refresh.click();
        await expect(refresh).toBeHidden();
      },
    };
    await use(shop);
    // A failed test keeps what nit logged beside its trace: CI's runner is gone once it ends.
    if (testInfo.status !== testInfo.expectedStatus) writeFileSync(testInfo.outputPath("nit.log"), nit.log());
    for (const repo of made) repo.remove();
  },
});
