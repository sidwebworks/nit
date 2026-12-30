import { expect, lines, newLine, test } from "../test.ts";

test("the diff's collapsed lines open from the keyboard, and their buttons say what they show", async ({
  shop,
  page,
}) => {
  const file = (changed: string) => lines(400, (n) => (n === 200 ? changed : `line ${n}`));
  await shop.open({ "a.ts": file("line 200") }, { "a.ts": file("price 200") });
  // The change shows its three lines of context either side; the rest is folded.
  await expect(newLine(page, 203)).toBeVisible();
  await expect(newLine(page, 204)).toHaveCount(0);

  // A hundred lines at a time, nearest the change first. Under the change, they push the button
  // out of view, and the keys go back to the code.
  await page
    .getByRole("button", { name: "Show more lines below the change above, of the 197 unmodified lines" })
    .focus();
  await page.keyboard.press("Space");
  await expect(newLine(page, 204)).toBeVisible();

  // Above it, they are drawn under the button, which keeps the focus: Enter again opens the rest.
  const above = (left: number) =>
    page.getByRole("button", { name: `Show more lines above the change below, of the ${left} unmodified lines` });
  await above(196).focus();
  await page.keyboard.press("Enter");
  await expect(newLine(page, 97)).toBeVisible();
  await expect(above(96)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(newLine(page, 1)).toBeVisible();
});
