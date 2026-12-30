import { expect, fileRow, newLine, test } from "../test.ts";

test("the file list's chips keep the files not viewed, with a comment or with a finding", async ({ shop, page }) => {
  await shop.open(
    { "a.ts": "one\n", "b.ts": "two\n", "c.ts": "three\n" },
    { "a.ts": "ONE\n", "b.ts": "TWO\n", "c.ts": "THREE\n" },
  );
  const chip = (name: string) =>
    page.getByRole("group", { name: "Show only" }).getByRole("button", { name: new RegExp(`^${name} \\d`) });

  // a.ts viewed, which opens b.ts, and a comment on b.ts.
  await fileRow(page, "a.ts").click();
  await page.getByRole("button", { name: "Viewed", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("b.ts");
  await newLine(page, 1).click();
  await page.keyboard.press("c");
  await page.keyboard.type("Why upper case?");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.getByRole("group", { name: "Comment draft" })).toBeHidden();

  await chip("Unviewed").click();
  await expect(chip("Unviewed")).toHaveAccessibleName("Unviewed 2");
  await expect(fileRow(page, "a.ts")).toHaveCount(0);
  await expect(fileRow(page, "c.ts")).toBeVisible();

  await chip("Comments").click();
  await expect(fileRow(page, "b.ts")).toBeVisible();
  await expect(fileRow(page, "c.ts")).toHaveCount(0);
  // Pressed again, it lists them all.
  await chip("Comments").click();
  await expect(fileRow(page, "a.ts")).toBeVisible();

  // A chip that keeps no file says so, and leads back to them all.
  await chip("Findings").click();
  await expect(page.getByText("No file has a finding to answer.")).toBeVisible();
  await page.getByRole("button", { name: "Show all files" }).click();
  await expect(fileRow(page, "a.ts")).toBeVisible();
  await expect(chip("Findings")).toHaveAttribute("aria-pressed", "false");
});
