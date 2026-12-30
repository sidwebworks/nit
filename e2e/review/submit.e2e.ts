import type { Page } from "@playwright/test";
import { expect, newLine, type Shop, test } from "../test.ts";

const SUMMARY = "Reads well.";

/** A pull request with one pending comment, its review written and ready to submit. */
async function writeReview({ shop, page }: { shop: Shop; page: Page }) {
  await shop.open({ "total.ts": "total\n" }, { "total.ts": "total in cents\n" });
  await newLine(page, 1).click();
  await page.keyboard.press("c");
  await page.keyboard.type("Why cents?");
  await page.keyboard.press("ControlOrMeta+Enter");
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  const summary = page.getByRole("textbox", { name: "Review summary" });
  await summary.fill(SUMMARY);
  return { summary, submit: page.getByRole("dialog").getByRole("button", { name: /^(Submit review|Try again)/ }) };
}

/** GitHub keeps what `what` names waiting until the returned function is called. */
function hold<K extends string>(github: Record<K, Promise<void> | null>, what: K) {
  let release = () => {};
  github[what] = new Promise((done) => {
    release = done;
  });
  return () => release();
}

test("a review GitHub refuses says why in the box, keeps the summary, and Try again posts it", async ({
  shop,
  github,
  page,
}) => {
  await shop.open({ "total.ts": "total\n" }, { "total.ts": "total in cents\n" });
  github.refuseReview = "Resource not accessible by personal access token";
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  const summary = page.getByRole("textbox", { name: "Review summary" });
  await summary.fill("Reads well.");
  await page
    .getByRole("dialog")
    .getByRole("button", { name: /^Submit review/ })
    .click();

  const said = page.getByRole("alert").filter({ hasText: "Not posted." });
  await expect(said).toContainText("Resource not accessible by personal access token");
  await expect(said).toContainText("Your text is kept.");
  await expect(summary).toHaveValue("Reads well.");

  github.refuseReview = null;
  await page.getByRole("button", { name: /^Try again/ }).click();
  await expect(said).toBeHidden();
  await expect(page.getByText("Review posted on #7")).toBeVisible();
  expect(github.reviews).toEqual([{ event: "COMMENT", body: SUMMARY }]);
});

test("a review submitted twice while GitHub takes its time posts once", async ({ shop, github, page }) => {
  const { submit, summary } = await writeReview({ shop, page });
  const release = hold(github, "holdReview");
  await submit.click();
  await summary.press("ControlOrMeta+Enter");
  await summary.press("ControlOrMeta+Enter");
  release();
  await expect(page.getByText("Review posted on #7")).toBeVisible();
  expect(github.reviews).toEqual([{ event: "COMMENT", body: SUMMARY }]);
  expect(github.threads.map((t) => t.body)).toEqual(["Why cents?"]);
});

test("a page reloaded while its review posts leaves nothing half done: the review is up, the comment no longer pending", async ({
  shop,
  github,
  page,
}) => {
  const { submit } = await writeReview({ shop, page });
  const release = hold(github, "holdReview");
  await submit.click();
  await expect.poll(() => github.threads.length).toBe(1);
  await page.reload();
  await expect(page.getByRole("navigation", { name: "File path" })).toBeVisible();
  release();
  await expect.poll(() => github.reviews.length).toBe(1);
  await page.reload();
  await expect(page.getByText("Why cents?")).toBeVisible();
  await expect(page.getByText(/^Pending/)).toBeHidden();
  expect(github.threads).toHaveLength(1);
});

test("a review whose answer is lost is found on GitHub, and isn't offered again", async ({ shop, github, page }) => {
  const { submit } = await writeReview({ shop, page });
  // Each try (the first, and the retries with its key) reaches nit, and its answer is lost.
  await page.route(/\/api\/v1\/reviews\/[^/]+\/github\/reviews$/, async (route) => {
    await route.fetch();
    await route.abort();
  });
  await submit.click();
  await expect(page.getByText("Review posted on #7")).toBeVisible();
  await expect(submit).toBeHidden();
  expect(github.reviews).toHaveLength(1);
});

test("a review that never got an answer says it may have posted, and keeps the text", async ({ shop, page }) => {
  const { submit, summary } = await writeReview({ shop, page });
  await page.route(/\/api\/v1\/reviews\/[^/]+\/github\/reviews$/, (route) => route.abort());
  await submit.click();
  const said = page.getByRole("alert").filter({ hasText: "This may have posted." });
  await expect(said).toContainText("Check the pull request before you try again.");
  await expect(summary).toHaveValue(SUMMARY);
});

test("a verdict GitHub refuses is said in the box, with the summary kept", async ({ shop, github, page }) => {
  const { submit, summary } = await writeReview({ shop, page });
  github.refuseVerdict = "Can not approve your own pull request";
  await submit.click();
  const said = page.getByRole("alert").filter({ hasText: "Not published." });
  await expect(said).toContainText("Can not approve your own pull request");
  await expect(summary).toHaveValue(SUMMARY);
  expect(github.reviews).toEqual([]);
});

test("the box asked for before nit has read the pull request opens once it has", async ({ shop, github, page }) => {
  const repo = shop.repo({ "total.ts": "total\n" }, { "total.ts": "total in cents\n" });
  const release = hold(github, "holdRead");
  await shop.review(repo);
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  await expect(page.getByRole("dialog")).toBeHidden();
  release();
  await expect(page.getByRole("textbox", { name: "Review summary" })).toBeVisible();
});

test("Submit is green, and stays green with what is wrong said in its box once a check has failed", async ({
  shop,
  github,
  page,
}) => {
  const button = page.getByRole("button", { name: /^Submit review/ }).first();
  /** Green, as painted: it is stronger than both red and blue. */
  const colour = () =>
    page.evaluate(() => {
      const submit = [...document.querySelectorAll("button")].find((b) => b.textContent?.startsWith("Submit review"));
      const canvas = document.createElement("canvas").getContext("2d");
      if (!submit || !canvas) return "none";
      canvas.fillStyle = getComputedStyle(submit).backgroundColor;
      canvas.fillRect(0, 0, 1, 1);
      const [red = 0, green = 0, blue = 0] = canvas.getImageData(0, 0, 1, 1).data;
      return green > red && green > blue ? "green" : "not green";
    });
  await shop.open({ "total.ts": "total\n" }, { "total.ts": "total in cents\n" });
  await expect(button).toBeVisible();
  await expect.poll(colour).toBe("green");

  const failing = shop.repo({ "total.ts": "total\n" }, { "total.ts": "total in euros\n" });
  github.failedChecks = ["Lint", "Page tests"];
  await shop.review(failing);
  await page.keyboard.press("ControlOrMeta+Shift+Enter");
  await expect(page.getByRole("dialog")).toContainText("2 checks failed");
  await expect.poll(colour).toBe("green");
});
