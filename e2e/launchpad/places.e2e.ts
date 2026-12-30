import { expect, test } from "../test.ts";

test("the sidebar narrows the list to a repository or a queue, a reload keeps it, and an empty one leads back", async ({
  shop,
  nit,
  page,
}) => {
  const repo = shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await shop.review(repo);
  const review = new URL(page.url()).pathname;
  await page.goto(nit.url);
  const row = page.locator(`a[href$="${review}"]`);
  const place = (name: string | RegExp) =>
    page.getByRole("navigation", { name: "Reviews shown" }).getByRole("link", { name });
  await expect(row).toBeVisible();
  // nit keeps what it read for 30 seconds: a pull request waiting in the test before this one may still be listed.
  await page.getByRole("button", { name: /^Refresh/ }).click();
  await expect(place(/^For review$/)).toBeVisible();

  await place(/^For review/).click();
  await expect(row).toBeHidden();
  await page.reload();
  await expect(place(/^For review/)).toHaveAttribute("aria-current", "page");

  await page.getByRole("button", { name: "Show all reviews" }).click();
  await row.hover();
  await page.keyboard.press("e");
  await expect(row).toBeHidden();

  await place(/^Archived/).click();
  await expect(row).toBeVisible();
});

test("a repository you archive leaves every list, stays out after a reload, and comes back from where it went", async ({
  shop,
  nit,
  page,
}) => {
  const repo = shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await shop.review(repo);
  const review = new URL(page.url()).pathname;
  await page.goto(nit.url);
  const row = page.locator(`a[href$="${review}"]`);
  await expect(row).toBeVisible();
  const places = page.getByRole("navigation", { name: "Reviews shown" });
  const { name } = repo;
  const place = page.locator(`[data-repo="${name}"]`);

  await place.getByRole("link").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Archive repository" }).click();
  await expect(place).toBeHidden();
  await expect(row).toBeHidden();
  await page.reload();
  await places.getByRole("button", { name: "Archived repositories, 1" }).click();
  await expect(row).toBeHidden();

  await place.hover();
  await place.getByRole("button", { name: /^Bring back/ }).click();
  await expect(row).toBeVisible();

  await places.getByRole("button", { name: "Repositories" }).click();
  await expect(place).toBeHidden();
  await page.reload();
  await expect(row).toBeVisible();
  await expect(place).toBeHidden();
});

test("in a phone's width a Launchpad row names its repository", async ({ shop, nit, page }) => {
  const repo = shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await shop.review(repo);
  const review = new URL(page.url()).pathname;
  await page.setViewportSize({ width: 390, height: 800 });
  await page.goto(nit.url);
  // The repository column is gone at this width: the name is in the row's title.
  const title = page.locator(`a[data-open][href$="${review}"]`);
  await expect(title.getByText(repo.name, { exact: true })).toBeVisible();
});
