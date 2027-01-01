import { expect, test } from "../test.ts";

test("the MCP setup is closed until asked for, and a search that finds it opens it", async ({ nit, shop, page }) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=ai`);
  const toggle = page.getByRole("button", { name: /^Connect using MCP/ });
  const command = page.getByText("nit mcp skill", { exact: false }).first();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(command).toBeHidden();
  await toggle.click();
  await expect(command).toBeVisible();
  await toggle.click();
  await expect(command).toBeHidden();
  await page.getByPlaceholder("Search settings").fill("mcp setup");
  await expect(command).toBeVisible();
});
