import type { Page } from "@playwright/test";
import { expect, fileRow, lines, test } from "../test.ts";

async function hideInList(page: Page, what: "Whitespace changes" | "Viewed files") {
  await page.getByRole("button", { name: /^Hide files/ }).click();
  await page.getByRole("menuitemcheckbox", { name: new RegExp(`^${what}`) }).click();
  await page.keyboard.press("Escape");
}

// total.ts changes on line 1; line 30 is far enough away that no hunk shows it.
const base = { "total.ts": lines(40), "notes.md": "notes\n" };
const feat = { "total.ts": lines(40, (n) => (n === 1 ? "line 1 rounds" : `line ${n}`)), "notes.md": "notes\nmore\n" };

test("with whitespace hidden, a viewed file stays viewed after a commit that only changes its whitespace", async ({
  shop,
  page,
}) => {
  const repo = await shop.open(base, feat);
  await hideInList(page, "Whitespace changes");
  await fileRow(page, "total.ts").click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("total.ts");
  await page.getByRole("button", { name: "Viewed", exact: true }).click();
  await expect(page.getByText("1 of 2 viewed")).toBeVisible();

  repo.commit(
    { "total.ts": lines(40, (n) => (n === 1 ? "line 1 rounds" : n === 30 ? "    line 30" : `line ${n}`)) },
    "Indent",
  );
  repo.commit({ "notes.md": "notes\nmore\nand more\n" }, "Touch another file");
  await shop.refresh();

  await expect(page.getByText("1 of 2 viewed")).toBeVisible();
  await expect(page.getByText("0 of 2 viewed")).toBeHidden();
});

test("a viewed file is no longer viewed once what it shows changes, and the count says so aloud", async ({
  shop,
  page,
}) => {
  const repo = await shop.open(base, feat);
  const said = page.locator('[data-foot-bar] [aria-live="polite"]').filter({ hasText: "viewed" });
  await fileRow(page, "total.ts").click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("total.ts");
  await page.getByRole("button", { name: "Viewed", exact: true }).click();
  await expect(said).toContainText("1 of 2 viewed");

  repo.commit({ "total.ts": lines(40, (n) => (n === 1 ? "line 1 rounds to cents" : `line ${n}`)) }, "Cents");
  await shop.refresh();

  await expect(said).toContainText("0 of 2 viewed");
});

test("with viewed files hidden, k goes back to the file you just marked viewed", async ({ shop, page }) => {
  await shop.open({ "a.ts": "a\n", "b.ts": "b\n" }, { "a.ts": "a2\n", "b.ts": "b2\n" });
  await hideInList(page, "Viewed files");
  const path = page.getByRole("navigation", { name: "File path" });
  await fileRow(page, "a.ts").click();
  await page.getByRole("button", { name: "Viewed", exact: true }).click();
  await expect(path).toContainText("b.ts");
  await expect(fileRow(page, "a.ts")).toBeHidden();

  await page.keyboard.press("k");

  await expect(path).toContainText("a.ts");
  await expect(page.getByRole("button", { name: "Viewed", exact: true })).toHaveAttribute("aria-pressed", "true");
});

test("the bar under the review opens the next unviewed file, and goes to a line by its number", async ({
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "a\n", "b.ts": "b\n" }, { "a.ts": "a\naa\naaa\n", "b.ts": "b\nbb\n" });
  const bar = page.getByRole("contentinfo");
  await expect(bar).toContainText("TypeScript");
  await bar.getByRole("button", { name: "0 of 2 viewed" }).click();
  await expect(page).toHaveURL(/file=b\.ts/);
  await bar.getByRole("button", { name: "0 of 2 viewed" }).click();
  await expect(page).toHaveURL(/file=a\.ts/);

  await bar.getByRole("button", { name: /^Line \d+$/ }).click();
  await page.keyboard.type("3");
  await page.keyboard.press("Enter");
  await expect(bar.getByRole("button", { name: "Line 3", exact: true })).toBeVisible();
});
