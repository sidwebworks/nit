import { expect, test } from "../test.ts";

/**
 * The code font is picked from the fonts on this machine (issue #16): choosing one leads the mono
 * stack, and Default puts nit's own stack back.
 */
test("a font installed here colours the code, and Default puts the mono stack back", async ({ nit, shop, page }) => {
  // Open a review first so nit's server is up; Settings then reads the fonts from the same nit.
  await shop.open({ "a.ts": "const a = 1;\n" }, { "a.ts": "const a = 2;\n" });
  await page.goto(`${nit.url}/settings?page=appearance`);
  const picker = page.getByRole("combobox", { name: "Code font" });
  await expect(picker).toBeVisible();
  await picker.click();

  // Menlo everywhere nit's CI runs; the first non-Default option otherwise.
  const menlo = page.getByRole("option", { name: "Menlo" });
  const chosen = (await menlo.count()) ? menlo : page.getByRole("option").nth(1);
  const label = (await chosen.textContent())?.trim() ?? "";
  await chosen.click();

  await expect
    .poll(() => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--font-mono")))
    .toContain(label);

  // Saved to config.toml, so a reload keeps it.
  await page.reload();
  await expect
    .poll(() => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--font-mono")))
    .toContain(label);

  await page.getByRole("button", { name: "Reset to default" }).click();
  await expect
    .poll(() => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--font-mono")))
    .toBe('ui-monospace, "SF Mono", "JetBrains Mono", Menlo, monospace');
});
