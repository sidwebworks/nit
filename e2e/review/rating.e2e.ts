import { expect, fileRow, lines, test } from "../test.ts";

// A two-line change to a function another file calls, beside a lock file made again: little to
// read, one place it can break.
const base = {
  "src/pay.ts": "export function chargeCard(amount: number) {\n  return amount;\n}\n",
  "src/checkout.ts": 'import { chargeCard } from "./pay";\n\nexport const total = chargeCard(5);\n',
};
const feat = {
  "src/pay.ts": "export function chargeCard(amount: number, currency: string) {\n  return amount;\n}\n",
  "pnpm-lock.yaml": lines(300, (n) => `lock ${n}`),
};

test("the review's level says why it's rated so, and a risk in it opens where it is", async ({ shop, page }) => {
  await shop.open(base, feat);
  // Named as it reads: the level, then the line counts it shows.
  const rating = page.getByRole("button", { name: /^Quick review\b.*, 1 risk$/ });
  await expect(rating).toHaveAccessibleName(/^Quick review\s*\+\d/);
  // Said aloud when it comes in.
  await expect(page.locator('[data-foot-bar] [aria-live="polite"]').filter({ has: rating })).toBeVisible();
  await rating.click();

  await expect(page.getByText("2 lines to read in 1 file")).toBeVisible();
  await expect(page.getByRole("list", { name: "Changed lines" }).getByRole("listitem")).toHaveText([
    "Code to read2 lines",
    "Generated and lock files300 lines",
  ]);
  // checkout.ts imports it and calls it.
  await page.getByRole("menuitem", { name: /chargeCard changed, and 2 places outside this change use it/ }).click();

  await expect(page.getByRole("menu")).toBeHidden();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("chargeCard");
});

test("the file list marks the file whose change reaches other places", async ({ shop, page }) => {
  await shop.open(base, feat);
  await expect(page.getByRole("button", { name: /^Quick review\b.*, 1 risk$/ })).toBeVisible();

  await expect(fileRow(page, "pay.ts")).toContainText("↗2");
});

test("the pull request panel shows what there is to read, and what was set aside", async ({ shop, page }) => {
  await shop.open(base, feat);
  await page.getByRole("button", { name: /^Pull request #7/ }).click();

  const card = page.getByRole("region", { name: "Review effort" });
  await expect(card).toContainText("Quick");
  await expect(card).toContainText("Look closely");
  await expect(card).toContainText("Skim");
  await expect(card).toContainText("Generated");
  await expect(card).toContainText("300");
});

test("the Launchpad shows the review you are on: its level, its risks and how far you got", async ({
  shop,
  nit,
  page,
}) => {
  const repo = shop.repo(base, feat);
  await shop.review(repo);
  await expect(page.getByRole("button", { name: /^Quick review/ })).toBeVisible();
  const review = new URL(page.url()).pathname;

  await page.goto(nit.url);
  await page.locator(`a[href$="${review}"]`).hover();
  await page.keyboard.press("Space");
  const peek = page.getByRole("region", { name: "The review you are on" });
  await expect(peek).toContainText("Quick review");
  await expect(peek).toContainText("chargeCard changed, and 2 places outside this change use it");
  await expect(peek).toContainText("0 of 2 files viewed");
});

test("a change nit finds no risk in says so, beside its green ring", async ({ shop, page }) => {
  await shop.open({ "docs/pay.md": "Cards\n" }, { "docs/pay.md": "Cards and cash\n" });
  await page.getByRole("button", { name: /^Quick review\b.*, no risks found$/ }).click();

  await expect(page.getByText("No risks found", { exact: true })).toBeVisible();
});

test("looking for hidden risks opens the AI pane on its co-review, which without AI says how to add it", async ({
  shop,
  page,
}) => {
  await shop.open(base, feat);
  await page.getByRole("button", { name: /^Quick review\b.*, 1 risk$/ }).click();
  await page.getByRole("menuitem", { name: "Look for hidden risks" }).click();

  await expect(page.getByRole("complementary", { name: "Beside the code" })).toContainText(
    "To run AI, add an Anthropic or OpenAI API key",
  );
});
