import { expect, newLine, test } from "../test.ts";

test("the shortcuts sheet's keyboard names a key's shortcuts and finds them in the list", async ({ shop, page }) => {
  await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
  await expect(page.getByText("two")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+/");
  const sheet = page.getByRole("dialog", { name: "Keyboard shortcuts" });
  await sheet.getByRole("button", { name: "Show what comes after g" }).click();
  await sheet.getByRole("button", { name: "g d: Go to definition" }).click();
  await expect(sheet.getByRole("button", { name: /^Go to definition/ })).toBeVisible();
  await expect(sheet.getByRole("button", { name: /^Find references/ })).toBeHidden();
});

test("Esc on the palette or the shortcuts sheet gives the focus back to what had it", async ({ shop, page }) => {
  await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
  const blame = page.getByRole("button", { name: "Inline blame" });
  await blame.focus();
  await page.keyboard.press("ControlOrMeta+/");
  await expect(page.getByRole("dialog", { name: "Keyboard shortcuts" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(blame).toBeFocused();

  await page.keyboard.press("ControlOrMeta+k");
  await expect(page.getByPlaceholder("Search files and commands…")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(blame).toBeFocused();
});

test("the palette opens with what acts on the line and the file, and typing leaves them to the search", async ({
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "one\n" }, { "a.ts": "two\n" });
  await newLine(page, 1).click();
  await page.keyboard.press("ControlOrMeta+k");
  const list = page.getByRole("listbox");
  const rows = list.getByRole("option");
  await expect(list.getByText("Here", { exact: true })).toBeVisible();
  await expect(rows.nth(0)).toContainText("Comment on selected lines");
  await expect(rows.nth(1)).toContainText("Suggest a change to these lines");
  await expect(rows.nth(2)).toContainText("Ask about these lines");
  await expect(rows.nth(3)).toContainText("Mark file as viewed");

  await page.keyboard.type("view");
  await expect(rows.first()).toBeVisible();
  await expect(list.getByText("Here", { exact: true })).toBeHidden();
  await page.keyboard.press("Escape");

  // Nothing acts on a line on the Overview.
  await page.getByRole("tab", { name: /^Overview/ }).click();
  await page.keyboard.press("ControlOrMeta+k");
  await expect(rows.first()).toBeVisible();
  await expect(list.getByText("Here", { exact: true })).toBeHidden();
});
