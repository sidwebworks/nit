import type { Page } from "@playwright/test";
import type { Repo } from "../nit.ts";
import { expect, onRequest, type Shop, test } from "../test.ts";

/** `feat`, whose one line origin's main has since changed its own way: merging it in would conflict. */
function behindMain(shop: Shop): Repo {
  const repo = shop.repo({ "total.ts": "total\n" }, { "total.ts": "feat's total\n" });
  repo.git("checkout", "-q", "main");
  repo.commit({ "total.ts": "main's total\n" });
  repo.git("update-ref", "refs/remotes/origin/main", "HEAD");
  repo.git("checkout", "-q", "feat");
  return repo;
}

/** What the server says merging would conflict on, so a missing warning isn't just a late one. */
const conflicts = (page: Page) =>
  page.evaluate(async () => {
    // Asked as the page asks it: a request on a connection to nit's events.
    const review = location.pathname.split("/")[2];
    const socket = new WebSocket(`${location.protocol === "https:" ? "wss:" : "ws:"}//${location.host}/api/v1/events`);
    const answer = await new Promise<{ conflicts?: unknown[] }>((resolve, reject) => {
      socket.onopen = () =>
        socket.send(JSON.stringify({ type: "request", id: 1, op: "change.merge", review, input: {} }));
      socket.onmessage = (message) => {
        const frame = JSON.parse(message.data);
        if (frame.id !== 1) return;
        if (frame.type === "result") resolve(frame.output);
        else if (frame.type === "problem") reject(new Error(frame.problem.detail));
      };
      socket.onerror = () => reject(new Error("nit's events didn't open"));
    });
    socket.close();
    return answer.conflicts?.length;
  });

/** The mark on the file's row in the tree. */
const marked = '[title^="Would conflict with main"]';
const warning = { name: "Merging main: 1 file would conflict" };

test("An open pull request warns of the files main would conflict with", async ({ shop, page }) => {
  await shop.review(behindMain(shop));
  await expect(page.getByRole("button", warning)).toBeVisible();
  await expect(page.locator(marked)).toBeVisible();
});

test("Merging main from the warning says it is under way, then shows the conflicts", async ({ shop, page }) => {
  await shop.review(behindMain(shop));
  await onRequest(page, "POST", "**/api/v1/reviews/*/conflicts/merge", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    await route.continue();
  });
  await page.getByRole("button", warning).click();
  await page.getByRole("menuitem", { name: "Merge main and resolve here" }).click();
  await expect(page.getByRole("menuitem", { name: "Merging main…" })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Abort/ })).toBeVisible({ timeout: 10_000 });
  await expect(page.getByRole("menuitem", { name: /main/ })).toBeHidden();
});

test("A merged pull request says so, and doesn't warn about merging main into it", async ({ shop, github, page }) => {
  const repo = behindMain(shop);
  github.prState = "MERGED";
  await shop.review(repo);
  await expect(page.getByRole("button", { name: "Pull request #7, merged" })).toBeVisible();
  expect(await conflicts(page)).toBe(1);
  await expect(page.getByRole("button", warning)).toBeHidden();
  // The file's row is drawn again, now that the conflict is known.
  await page.keyboard.press("v");
  await expect(page.locator('[title^="Viewed"]')).toBeVisible();
  await page.keyboard.press("v");
  await expect(page.locator('[title^="Viewed"]')).toBeHidden();
  await expect(page.locator(marked)).toBeHidden();
});

test("New commits on a merged branch are new work, which main can conflict with", async ({ shop, github, page }) => {
  const repo = behindMain(shop);
  github.prState = "MERGED";
  repo.commit({ "more.ts": "more\n" });
  await shop.review(repo);
  await expect(page.getByRole("button", warning)).toBeVisible();
  await expect(page.getByRole("button", { name: "Pull request #7, merged" })).toBeHidden();
});
