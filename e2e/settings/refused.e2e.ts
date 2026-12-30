import { chmodSync } from "node:fs";
import { expect, onRequest, problem, test } from "../test.ts";

test("a setting nit can't save goes back and says why, and Try again saves it once it can", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=diff`);
  const wrap = page.getByRole("switch", { name: "Wrap long lines" });
  const before = await wrap.getAttribute("aria-checked");
  const said = page.locator(".toast").filter({ hasText: "Couldn't save that setting" });
  chmodSync(nit.configDir, 0o555);
  try {
    await wrap.click();
    await expect(said).toBeVisible();
    await expect(wrap).toHaveAttribute("aria-checked", String(before));
  } finally {
    chmodSync(nit.configDir, 0o755);
  }
  // Settled first: it slides up into view, and on a slow machine a click as it moves misses Try again.
  await said.evaluate((toast) => Promise.all(toast.getAnimations({ subtree: true }).map((a) => a.finished)));
  await said.getByText("Try again").click();
  await expect(said).toBeHidden();
  await expect(wrap).toHaveAttribute("aria-checked", String(before !== "true"));
});

test("a switch moves at once and stays while nit saves it, and one nit can't save goes back", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  let saves = 0;
  let isRefused = false;
  await onRequest(page, "PUT", "**/api/v1/config/*", async (route) => {
    saves++;
    await new Promise((resolve) => setTimeout(resolve, 600));
    if (isRefused) await route.fulfill(problem(500, "The disk is full", "internal"));
    else await route.continue();
  });
  await page.goto(`${nit.url}/settings?page=mcp`);
  const fetches = page.getByRole("switch", { name: "Fetch a dependency's source" });
  const before = await fetches.getAttribute("aria-checked");
  const after = String(before !== "true");
  /** Where the switch has been since it was clicked. */
  const watch = () =>
    page.evaluate(() => {
      const el = document.querySelector(`[role="switch"][aria-label="Fetch a dependency's source"]`) as Element;
      const been: (string | null)[] = [];
      new MutationObserver(() => been.push(el.getAttribute("aria-checked"))).observe(el, {
        attributeFilter: ["aria-checked"],
      });
      Object.assign(window, { been });
      return been;
    });
  const been = () => page.evaluate(() => (window as unknown as { been: string[] }).been);

  await watch();
  await fetches.click();
  await expect(fetches).toHaveAttribute("aria-checked", after);
  await fetches.click();
  await new Promise((resolve) => setTimeout(resolve, 1_500));
  expect(saves).toBe(1);
  expect(await been()).toEqual([after]);

  isRefused = true;
  await fetches.click();
  await expect(page.locator(".toast").filter({ hasText: "The disk is full" })).toBeVisible();
  await expect(fetches).toHaveAttribute("aria-checked", after);
});
