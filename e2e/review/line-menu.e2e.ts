import { expect, fileRow, newLine, test } from "../test.ts";

// cart.ts changes the line that calls total; price.ts, where total is defined, is not in the review.
const base = {
  "price.ts": "export function total(n: number) {\n  return n * 2;\n}\n",
  "cart.ts": 'import { total } from "./price";\n\nexport const sum = total(1);\n',
};
const feat = { ...base, "cart.ts": 'import { total } from "./price";\n\nexport const sum = total(2);\n' };

test("right-clicking a name offers its lookups first, and Go to definition opens the file it is in", async ({
  shop,
  page,
}) => {
  await shop.open(base, feat);
  await fileRow(page, "cart.ts").click();
  await newLine(page, 3).getByText("total", { exact: true }).click({ button: "right" });

  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitem").first()).toHaveText(/^Go to definition of total/);
  await menu.getByRole("menuitem", { name: /^Go to definition of total/ }).click();

  await expect(page.getByText("Not in this review")).toBeVisible();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("price.ts");
  await expect(menu).toBeHidden();
});

test("a file outside the review has the menu too, without what writes to the review", async ({ shop, page }) => {
  await shop.open(base, feat);
  await fileRow(page, "cart.ts").click();
  await newLine(page, 3).getByText("total", { exact: true }).click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Go to definition of total/ }).click();
  await expect(page.getByText("Not in this review")).toBeVisible();

  await page.locator('[data-line="1"]').getByText("total", { exact: true }).click({ button: "right" });
  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitem", { name: /^Find references/ })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: /^Go back/ })).toBeVisible();
  await expect(menu.getByRole("menuitem", { name: /^Comment/ })).toHaveCount(0);

  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
});

test("Shift+F10 opens the cursor line's menu on screen, and a click outside closes it", async ({ shop, page }) => {
  await shop.open(base, feat);
  await fileRow(page, "cart.ts").click();
  await newLine(page, 3).click();
  await page.keyboard.press("Shift+F10");

  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitem", { name: /^Comment/ })).toBeVisible();
  const box = await menu.boundingBox();
  if (!box) throw new Error("the menu has no box");
  const view = await page.evaluate(() => ({ width: innerWidth, height: innerHeight }));
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(view.width);
  expect(box.y + box.height).toBeLessThanOrEqual(view.height);

  await page.mouse.move(view.width - 20, view.height - 20);
  await page.mouse.down();
  await page.mouse.up();
  await expect(menu).toBeHidden();
});

test("Shift-right-click leaves the browser's own menu", async ({ shop, page }) => {
  await shop.open(base, feat);
  await fileRow(page, "cart.ts").click();
  await newLine(page, 3).click({ button: "right", modifiers: ["Shift"] });
  await expect(page.getByRole("menu")).toHaveCount(0);
  await newLine(page, 3).click({ button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
});
