import type { Locator } from "@playwright/test";
import { expect, fileRow, lines, test } from "../test.ts";

/** As coming back to the tab: the page reads the review again. */
const comeBack = () => document.dispatchEvent(new Event("visibilitychange"));

test("main merged in: coming back shows the branch's own change, not main's files, and nothing is out of date", async ({
  shop,
  page,
}) => {
  const repo = await shop.open({ "total.ts": lines(5) }, { "total.ts": lines(5, (n) => `line ${n} changed`) });
  // Main moves on by two files, and is merged into the branch being reviewed.
  repo.git("checkout", "-q", "main");
  repo.commit({ "from-main.ts": lines(3), "also-from-main.ts": lines(3) }, "Main moves on");
  repo.git("checkout", "-q", "feat");
  repo.git("merge", "-q", "--no-edit", "main");
  repo.write({ "mine.ts": lines(2) });

  const outOfDate = page.getByRole("button", { name: "Refresh R" });
  await expect(outOfDate).toBeVisible();
  await page.evaluate(comeBack);

  await expect(fileRow(page, "mine.ts")).toBeVisible();
  await expect(outOfDate).toBeHidden();
  await expect(fileRow(page, "from-main.ts")).toHaveCount(0);
});

test("out of date is a card at the foot of the window until Refresh, and hides nothing there", async ({
  shop,
  page,
}) => {
  const repo = await shop.open({ "total.ts": lines(90) }, { "total.ts": lines(90, (n) => `line ${n} changed`) });
  repo.write({ "mine.ts": lines(2) });
  const card = page.locator(".standing-card").filter({ hasText: "Out of date" });
  await expect(card).toContainText("files edited");
  const boxOf = async (what: Locator) => {
    await what.evaluate((el) => Promise.all(el.getAnimations({ subtree: true }).map((a) => a.finished)));
    const box = await what.boundingBox();
    if (!box) throw new Error("it has no box");
    return box;
  };
  const top = (await boxOf(card)).y;
  const foot = await boxOf(page.locator("[data-foot-bar]"));
  expect(foot.y - top).toBeLessThan(100);

  // The last line scrolls clear of it.
  await page.locator("[data-diff-scroll]").evaluate((el) => el.scrollTo({ top: el.scrollHeight }));
  const last = page.getByText("line 90 changed").last();
  await expect(last).toBeInViewport();
  await expect.poll(async () => (await boxOf(last)).y + (await boxOf(last)).height).toBeLessThanOrEqual(top);

  // So does the bar for the lines selected.
  await last.click();
  await page.keyboard.press("Shift+ArrowUp");
  const selection = page.getByText("2 lines", { exact: true });
  await expect(selection).toBeVisible();
  const bar = await boxOf(selection);
  expect(bar.y + bar.height).toBeLessThanOrEqual(top);

  // Nothing dismisses it: it goes once the review is read again.
  await expect(card.getByRole("button")).toHaveText([/^Refresh/]);
  await shop.refresh();
  await expect(card).toBeHidden();
  await expect(fileRow(page, "mine.ts")).toBeVisible();
});
