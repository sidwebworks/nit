import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, fileRow, lines, newLine, test } from "../test.ts";

test("a file's owners show in its header, and People suggests reviewers and says who wrote the lines", async ({
  shop,
  github,
  page,
}) => {
  const price = (second: string) => lines(6, (n) => (n === 2 ? second : `line ${n}`));
  const repo = shop.repo({ CODEOWNERS: "/src/ @acme/shop\n", "src/price.ts": price("line 2") }, { "notes.md": "n\n" });
  // Bea rewrote line 2 on main before the branch was made on it; the review (Ann's) changes it again.
  repo.git("checkout", "-q", "main");
  writeFileSync(join(repo.dir, "src/price.ts"), price("bea's line"));
  repo.git("commit", "-q", "-am", "Price", "--author", "Bea <bea@example.com>");
  repo.git("update-ref", "refs/remotes/origin/main", "HEAD");
  repo.git("checkout", "-q", "feat");
  repo.git("rebase", "-q", "main");
  repo.commit({ "src/price.ts": price("ann's line") }, "Price again");
  github.reset(repo.git("rev-parse", "HEAD"), repo.git("rev-parse", "main"));
  await shop.review(repo);

  await fileRow(page, "price.ts").click();
  const owners = page.getByRole("button", { name: "Owners: @acme/shop" });
  await expect(owners).toBeVisible();
  await owners.click();
  await expect(page.getByRole("tab", { name: "People" })).toHaveAttribute("aria-selected", "true");

  // The owner first, then who changed the file lately; Ann, the change's author, is left out.
  const suggested = page.getByRole("list", { name: "Suggested reviewers" });
  await expect(suggested.getByRole("listitem")).toHaveCount(2);
  await expect(suggested.getByRole("listitem").first()).toContainText("@acme/shop");
  await expect(suggested.getByRole("listitem").first()).toContainText("owns /src/");
  await expect(suggested.getByRole("listitem").nth(1)).toContainText("Bea");
  await expect(suggested.getByRole("listitem").nth(1)).toContainText("changed 1 of these files lately");

  // Of this file: who last changed each line the diff shows, on both sides. Ann, the change's
  // author, wrote the four unchanged lines and the new line 2; Bea wrote the line 2 it replaces.
  const file = page.getByRole("list", { name: "Who wrote these lines" });
  await expect(file.getByRole("listitem").first()).toContainText("Ann");
  await expect(file.getByRole("listitem").first()).toContainText("Author");
  await expect(file.getByRole("listitem").first()).toContainText("5 lines of 6 here");
  await expect(file.getByRole("listitem").nth(1)).toContainText("Bea");
  await expect(file.getByRole("listitem").nth(1)).toContainText("1 line of 6 here");
  await expect(page.getByRole("region", { name: "People" })).toContainText("by /src/");

  // Picking people: their @-names (else their names) are copied together, and Esc lets them go.
  const bea = file.getByRole("button", { name: "Bea", exact: true });
  await bea.click();
  await expect(bea).toHaveAttribute("aria-pressed", "true");
  // Her line, the one the review replaced, is marked in her colour in the diff; Ann's new one isn't.
  const removed = page.locator('[data-line="2"][data-line-type="change-deletion"]');
  const added = page.locator('[data-line="2"][data-line-type="change-addition"]');
  await expect(removed).toHaveAttribute("data-nit-who", "0");
  await expect(added).not.toHaveAttribute("data-nit-who");
  await suggested.getByRole("button", { name: "@acme/shop", exact: true }).click();
  await expect(page.getByText("2 people picked")).toBeVisible();
  await page.getByRole("button", { name: "Copy @-names" }).click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe("Bea @acme/shop");
  await page.keyboard.press("Escape");
  await expect(bea).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByText("2 people picked")).toBeHidden();
  await expect(removed).not.toHaveAttribute("data-nit-who");

  // A suggestion opens to the files that make it one, and a file opens in the review.
  await fileRow(page, "notes.md").click();
  await suggested.getByRole("button", { name: "Show Bea's files" }).click();
  const files = page.getByRole("list", { name: "Bea's files" });
  await expect(files).toContainText("price.ts");
  await expect(files).toContainText(/changed (just now|.* ago)/);
  await files.getByRole("button", { name: /price\.ts/ }).click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("price.ts");

  // A file no rule owns has no owners in its header, and the tab says why.
  await fileRow(page, "notes.md").click();
  await expect(page.getByRole("button", { name: /^Owners:/ })).toBeHidden();
  await expect(page.getByRole("region", { name: "People" })).toContainText("No rule in CODEOWNERS matches this file.");
});

test("inline blame says who last changed a run of lines, and its commit is a click away", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "one\ntwo\nthree\n" }, { "a.ts": "one\nTWO\nthree\n" });
  const line = newLine(page, 2);
  await expect(line).toBeVisible();
  await expect(line).not.toHaveAttribute("data-nit-blame");

  // Off by default; the header's switch turns it on, and the setting keeps it.
  await page.getByRole("button", { name: "Inline blame" }).click();
  await expect(line).toHaveAttribute("data-nit-blame", /· (just now|.* ago)$/);
  // Line 3 is the base's, line 2 the branch's: each run says who once, at its start.
  await expect(newLine(page, 3)).toHaveAttribute("data-nit-blame", /· /);
  // The words are drawn, not text: copying the line leaves them out.
  expect(await line.textContent()).toBe("TWO");

  // The pointer on the words shows the commit; a click opens the commit in a popover, which can
  // show it among the review's commits without leaving this page.
  const end = await line.evaluate((row) => {
    const text = document.createRange();
    text.selectNodeContents(row);
    const box = [...text.getClientRects()].at(-1);
    if (!box) throw new Error("the line has no text box");
    return { x: box.right, y: box.top + box.height / 2 };
  });
  await page.mouse.move(end.x + 50, end.y);
  const card = page.getByRole("tooltip");
  await expect(card).toContainText("click for the commit");
  await page.mouse.click(end.x + 50, end.y);
  const commit = page.getByRole("dialog", { name: /^Commit / });
  await expect(commit).toBeVisible();
  await expect(commit).toContainText("a.ts");
  const path = new URL(page.url()).pathname;
  await commit.getByRole("button", { name: "Show in Commits" }).click();
  await expect(page.getByRole("region", { name: "Commits" })).toBeVisible();
  expect(new URL(page.url()).pathname).toBe(path);

  // A line from before the change names a commit this review doesn't list: its popover offers
  // to review it alone, and opening the popover doesn't leave the page.
  await page.getByRole("tab", { name: /^Files/ }).click();
  const oldEnd = await newLine(page, 3).evaluate((row) => {
    const text = document.createRange();
    text.selectNodeContents(row);
    const box = [...text.getClientRects()].at(-1);
    if (!box) throw new Error("the line has no text box");
    return { x: box.right, y: box.top + box.height / 2 };
  });
  await page.mouse.move(oldEnd.x + 50, oldEnd.y);
  await page.mouse.click(oldEnd.x + 50, oldEnd.y);
  const before = page.getByRole("dialog", { name: /^Commit / });
  await expect(before.getByRole("button", { name: "Review it alone" })).toBeVisible();
  expect(new URL(page.url()).pathname).toBe(path);
  await page.keyboard.press("Escape");
  await expect(before).toBeHidden();

  await page.goto(`${nit.url}/settings?page=diff`);
  await expect(page.getByRole("switch", { name: "Inline blame" })).toHaveAttribute("aria-checked", "true");
});

test("inline blame keeps a split view's rows side by side, an empty line's too", async ({ shop, page }) => {
  // The branch adds an empty line: on the new side it starts a run of its own, so it has a label.
  await shop.open({ "a.ts": "one\ntwo\nthree\n" }, { "a.ts": "one\n\ntwo\nthree\n" });
  await expect(page.getByRole("button", { name: "Split" })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Inline blame" }).click();
  await expect(newLine(page, 2)).toHaveAttribute("data-nit-blame", /· /);

  const old = await page.locator('[data-deletions] [data-line="2"]').boundingBox();
  const now = await newLine(page, 3).boundingBox();
  expect(now?.y).toBeCloseTo(old?.y ?? Number.NaN, 0);
  const heights = await page
    .locator("[data-line]")
    .evaluateAll((rows) => rows.map((r) => r.getBoundingClientRect().height));
  const firstHeight = heights[0];
  if (firstHeight === undefined) throw new Error("no lines to measure");
  for (const h of heights) expect(h).toBeCloseTo(firstHeight, 1);
});
