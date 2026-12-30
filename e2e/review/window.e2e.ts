import { expect, fileRow, newLine, test } from "../test.ts";

test("the pages, the panes and a repository with no changes are one window: nothing covers the code", async ({
  shop,
  page,
}) => {
  await shop.open(
    { "total.ts": "export const total = 1;\n", "docs/readme.md": "# Totals\n" },
    { "total.ts": "export const total = 2;\n" },
  );
  const files = page.getByRole("complementary", { name: "Files" });
  const beside = page.getByRole("complementary", { name: "Beside the code" });

  // Each page is one click away, and a reload stays on it.
  await page.getByRole("tab", { name: /^Commits/ }).click();
  await expect(page.getByRole("region", { name: "Commits" })).toBeVisible();
  await page.reload();
  await expect(page.getByRole("region", { name: "Commits" })).toBeVisible();
  await page.getByRole("tab", { name: /^Files/ }).click();

  // Comments and AI sit beside the code, and no dialog opens for them.
  await beside.getByRole("tab", { name: /^Comments/ }).click();
  await beside.getByRole("tab", { name: "AI" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  // A search result opens in the middle, and the results stay. What is typed right after the
  // shortcut is the search, not shortcuts of the page.
  await page.keyboard.press("ControlOrMeta+Shift+f");
  await page.keyboard.type("Totals");
  await expect(page.getByRole("textbox", { name: "Search text" })).toHaveValue("Totals");
  await files.getByRole("button", { name: /Totals/ }).click();
  await expect(page.getByText("Not in this review")).toBeVisible();
  await expect(files.getByRole("button", { name: /Totals/ })).toBeVisible();
});

test("a side pane in a narrow window holds the keyboard, and Esc gives it back to its button", async ({
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "one\n", "b.ts": "two\n" }, { "a.ts": "ONE\n", "b.ts": "TWO\n" });
  await page.setViewportSize({ width: 1000, height: 800 });
  const toggle = page.getByRole("button", { name: /^Show the left pane/ });
  await toggle.click();
  const files = page.getByRole("dialog", { name: "Files" });
  await expect(files).toBeVisible();
  // Tab never lands on the window under the veil. Past the pane's last control it may go to the
  // browser's own controls (body here), as a modal <dialog>'s does.
  for (let i = 0; i < 8; i++) {
    await page.keyboard.press("Tab");
    expect(
      await files.evaluate((d) => d.contains(document.activeElement) || document.activeElement === document.body),
    ).toBe(true);
  }
  await fileRow(page, "b.ts").focus();
  await page.keyboard.press("Escape");
  await expect(files).toBeHidden();
  await expect(toggle).toBeFocused();

  // Picking a file closes it too, and leaves the focus to the code.
  await toggle.click();
  await fileRow(page, "b.ts").click();
  await expect(files).toBeHidden();
  await expect(toggle).not.toBeFocused();
});

test("the status bar fits a phone's width, and keeps every item's name", async ({ shop, page }) => {
  await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
  await expect(newLine(page, 1)).toBeVisible();
  for (const width of [390, 360]) {
    await page.setViewportSize({ width, height: 800 });
    // Its words are out of sight, not out of its name.
    await expect(page.getByRole("button", { name: /^Quick review/ })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
  }
});
