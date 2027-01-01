import { expect, test } from "../test.ts";

test("a page for one repository finds it by typing, among those nit has reviewed", async ({ nit, shop, page }) => {
  const first = await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const second = await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const picker = page.getByRole("combobox", { name: "Repository", exact: true });
  const find = page.getByRole("combobox", { name: "Find a scope" });
  for (const [name, has] of [
    ["bindings", false],
    ["review-style", false],
    ["languages", true],
  ] as const) {
    await page.goto(`${nit.url}/settings?page=${name}`);
    await picker.click();
    await expect(page.getByRole("option", { name: "Everywhere" })).toHaveCount(has ? 1 : 0);
    await find.fill("no-such-repository");
    await expect(page.getByText("nit hasn't reviewed a repository of that name.")).toBeVisible();
    for (const repo of [first, second]) {
      if (!(await find.isVisible())) await picker.click();
      await find.fill(repo.name);
      await page.getByRole("option", { name: repo.name }).click();
      await expect(picker).toContainText(repo.name);
    }
  }
});
