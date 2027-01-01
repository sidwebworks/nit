import { expect, test } from "../test.ts";

test("a group of the Launchpad closes, stays closed after a reload, and opens for what you search", async ({
  shop,
  nit,
  page,
}) => {
  const repo = shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await shop.review(repo);
  const review = new URL(page.url()).pathname;
  await page.goto(nit.url);
  const row = page.locator(`[data-row]:has(a[href$="${review}"])`);
  const group = page.getByRole("button", { name: /^Open now/ }).last();
  await expect(row).toBeVisible();

  await group.click();
  await expect(row).toBeHidden();
  await expect(group).toHaveAttribute("aria-expanded", "false");
  await expect(group).toContainText(/\d/);

  await page.reload();
  await expect(group).toHaveAttribute("aria-expanded", "false");
  await expect(row).toBeHidden();

  await page.getByRole("textbox", { name: "Filter reviews" }).fill(repo.name.split("/").at(-1) ?? "");
  await expect(row).toBeVisible();
  await page.getByRole("textbox", { name: "Filter reviews" }).fill("");
  await expect(row).toBeHidden();

  await group.click();
  await expect(row).toBeVisible();
});
