import { expect, test } from "../test.ts";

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
