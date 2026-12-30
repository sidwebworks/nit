import { expect, test } from "../test.ts";

test("a licence the keychain holds back is said once, asked for until it is answered, and then shown", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  let isHeld = true;
  let asks = 0;
  await page.route(/\/api\/v1\/license(\?.*)?$/, async (route) => {
    asks++;
    const license = JSON.parse(await (await route.fetch()).text());
    await route.fulfill({
      json: { ...license, edition: { edition: "community", locked: "no-key" }, keychainWaiting: isHeld },
    });
  });
  await page.goto(`${nit.url}/settings?page=pro`);
  const said = page.locator(".toast").filter({ hasText: "may read its keychain" });
  await expect(said).toBeVisible();
  // Not known is not Community: it says neither, and offers no trial.
  await expect(page.getByText("Community", { exact: true })).toHaveCount(0);
  await expect.poll(() => asks > 2).toBe(true);
  await expect(said).toHaveCount(1);

  isHeld = false;
  await expect(page.getByText("Community", { exact: true }).first()).toBeVisible();
  await expect(page.getByRole("link", { name: "Start free trial" }).first()).toBeVisible();
  const known = asks;
  await new Promise((resolve) => setTimeout(resolve, 2_500));
  expect(asks).toBe(known);
});

test("a review of a Community nit says what is Pro's, and Check again takes that away once a key works", async ({
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const review = page.url();
  let isPro = false;
  await page.route(/\/api\/v1\/license(\?.*)?$/, async (route) => {
    const license = JSON.parse(await (await route.fetch()).text());
    const edition = isPro ? { edition: "pro", reason: "local" } : { edition: "community", locked: "no-key" };
    await route.fulfill({ json: { ...license, edition } });
  });
  await page.goto(review);
  const marked = page.getByRole("button", { name: "Ask AI for a reading order · nit Pro" });
  await expect(marked).toBeVisible();
  await page.keyboard.press("ControlOrMeta+,");
  await page.getByRole("button", { name: "Upgrade to Pro" }).click();
  await expect(page.getByRole("link", { name: "Start free trial" }).first()).toBeVisible();
  isPro = true;
  await page.getByRole("button", { name: "Check again" }).last().click();
  await expect(page.getByRole("link", { name: "Start free trial" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(marked).toHaveCount(0);
});
