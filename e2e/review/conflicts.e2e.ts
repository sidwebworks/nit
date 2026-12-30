import { expect, lines, test } from "../test.ts";

/** Whether git is in the middle of a merge. */
const merging = (repo: { git(...args: string[]): string }) => {
  try {
    repo.git("rev-parse", "-q", "--verify", "MERGE_HEAD");
    return true;
  } catch {
    return false;
  }
};

/** `feat` and `main` both change `total.ts`'s one line, and `feat` merges `main`: git stops on it. */
function conflict(repo: { git(...args: string[]): string; commit(files: Record<string, string>): string }) {
  repo.git("checkout", "-q", "main");
  repo.commit({ "total.ts": "main's total\n" });
  repo.git("checkout", "-q", "feat");
  try {
    repo.git("merge", "-q", "main");
  } catch {
    // git exits non-zero when the merge stops on a conflict, which is the point.
  }
}

test("Abort the merge in the palette asks on its row, and only the second Enter aborts", async ({ shop, page }) => {
  const repo = await shop.open({ "total.ts": "total\n" }, { "total.ts": "feat's total\n" });
  conflict(repo);
  await page.getByRole("button", { name: "1 file in conflict. Resolve" }).click();
  await expect(page.getByText("Merging main into feat")).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await expect(page.getByPlaceholder("Search files and commands…")).toBeFocused();
  await page.keyboard.type("Abort the merge");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("option", { name: "Abort the merge? Your picks are dropped." })).toBeVisible();
  expect(merging(repo)).toBe(true);

  await page.keyboard.press("Enter");
  await expect(page.getByText("Merging main into feat")).toBeHidden();
  expect(merging(repo)).toBe(false);
});

test("Esc takes the palette's question back without aborting", async ({ shop, page }) => {
  const repo = await shop.open({ "total.ts": "total\n" }, { "total.ts": "feat's total\n" });
  conflict(repo);
  await page.getByRole("button", { name: "1 file in conflict. Resolve" }).click();

  await page.keyboard.press("ControlOrMeta+k");
  await expect(page.getByPlaceholder("Search files and commands…")).toBeFocused();
  await page.keyboard.type("Abort the merge");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("option", { name: "Abort the merge…" })).toBeVisible();
  await page.keyboard.press("Escape");
  expect(merging(repo)).toBe(true);
});

test("the whole file shows with each conflict in its place, and taking a side puts its lines there", async ({
  shop,
  page,
}) => {
  const file = (first: string, last: string) => `${first}\n${lines(80)}${last}\n`;
  const repo = await shop.open({ "total.ts": file("one", "two") }, { "total.ts": file("feat one", "feat two") });
  repo.git("checkout", "-q", "main");
  repo.commit({ "total.ts": file("main one", "main two") });
  repo.git("checkout", "-q", "feat");
  try {
    repo.git("merge", "-q", "main");
  } catch {
    // The merge stops on the conflicts.
  }
  await page.getByRole("button", { name: "1 file in conflict. Resolve" }).click();

  const first = page.getByRole("region", { name: "Conflict 1", exact: true });
  const second = page.getByRole("region", { name: "Conflict 2", exact: true });
  await expect(second).toContainText("main two");
  // The first key pressed is one that needs the file read: both sides.
  await page.keyboard.press("3");
  await expect(first.getByRole("textbox", { name: "Result" })).toHaveValue("feat one\nmain one\n");
  await page.keyboard.press("2");
  await page.keyboard.press("n");
  await expect(first).toContainText("main one");
  await expect(first).not.toContainText("feat one");

  // What both sides have folds between them, and comes back at a press.
  await page.getByRole("button", { name: "56 unchanged lines" }).click();
  await expect(page.getByRole("button", { name: /unchanged line/ })).toBeHidden();
});

test("a file one side deleted shows both sides, and deleting it takes theirs", async ({ shop, page }) => {
  const repo = await shop.open({ "old.ts": "one\ntwo\n" }, { "old.ts": "ten\ntwo\n" });
  repo.git("checkout", "-q", "main");
  repo.git("rm", "-q", "old.ts");
  repo.git("commit", "-q", "-m", "Drop old.ts");
  repo.git("checkout", "-q", "feat");
  try {
    repo.git("merge", "-q", "main");
  } catch {
    // The merge stops on the conflict.
  }
  await page.getByRole("button", { name: "1 file in conflict. Resolve" }).click();

  await expect(page.getByText("main deleted this file and feat changed it.")).toBeVisible();
  await expect(page.getByText("ten")).toBeVisible();
  await page.getByRole("button", { name: /Delete the file/ }).click();
  await expect(page.getByText("Every conflict is resolved")).toBeVisible();
  expect(repo.git("status", "--porcelain", "--", "old.ts").trim()).toBe("D  old.ts");
});

test("a narrow window keeps the files in conflict, and Abort, under the file's name", async ({ shop, page }) => {
  const repo = await shop.open({ "a.ts": "a\n", "b.ts": "b\n" }, { "a.ts": "feat a\n", "b.ts": "feat b\n" });
  repo.git("checkout", "-q", "main");
  repo.commit({ "a.ts": "main a\n", "b.ts": "main b\n" });
  repo.git("checkout", "-q", "feat");
  try {
    repo.git("merge", "-q", "main");
  } catch {
    // The merge stops on the conflicts.
  }
  await page.getByRole("button", { name: "2 files in conflict. Resolve" }).click();
  await page.setViewportSize({ width: 620, height: 800 });

  await page.getByRole("button", { name: /^a\.ts\. Files in conflict/ }).click();
  await page.getByRole("dialog", { name: "Files in conflict" }).getByRole("button", { name: "b.ts" }).click();
  await page.getByRole("button", { name: /^b\.ts\. Files in conflict/ }).click();
  await page.getByRole("button", { name: "Abort", exact: true }).click();
  await page.getByRole("button", { name: "Abort the merge?" }).click();
  await expect(page.getByRole("button", { name: /Files in conflict/ })).toBeHidden();
  expect(merging(repo)).toBe(false);
});

test("a resolved file shows the result against each side, and the last one how to finish", async ({ shop, page }) => {
  const repo = await shop.open({ "a.ts": "one\n" }, { "a.ts": "feat\n" });
  repo.git("checkout", "-q", "main");
  repo.commit({ "a.ts": "main\n" });
  repo.git("checkout", "-q", "feat");
  try {
    repo.git("merge", "-q", "main");
  } catch {
    // The merge stops on the conflict.
  }
  await page.getByRole("button", { name: "1 file in conflict. Resolve" }).click();
  await page
    .getByRole("region", { name: "Conflict 1", exact: true })
    .getByRole("button", { name: /^Take/ })
    .first()
    .click();
  await page.getByRole("button", { name: /Mark resolved/ }).click();

  await expect(page.getByText("Every conflict is resolved")).toBeVisible();
  await expect(page.getByRole("button", { name: "git merge --continue" })).toBeVisible();
  await expect(page.getByRole("region", { name: "The result against feat" })).toContainText(
    "The result is the file as feat has it",
  );
  await expect(page.getByRole("region", { name: "The result against main" })).toContainText("+1");

  await page.getByRole("button", { name: "Put back in conflict", exact: true }).click();
  await expect(page.getByRole("region", { name: "Conflict 1", exact: true })).toBeVisible();
});

test("a file alone has the whole width, and among several its conflicts are listed under it", async ({
  shop,
  page,
}) => {
  const ends = (first: string, last: string) => `${first}\n${lines(20)}${last}\n`;
  const merge = (repo: { git(...args: string[]): string }) => {
    try {
      repo.git("merge", "-q", "main");
    } catch {
      // The merge stops on the conflicts.
    }
  };
  const one = await shop.open({ "a.ts": "a\n" }, { "a.ts": "feat a\n" });
  one.git("checkout", "-q", "main");
  one.commit({ "a.ts": "main a\n" });
  one.git("checkout", "-q", "feat");
  merge(one);
  await page.getByRole("button", { name: "1 file in conflict. Resolve" }).click();
  await expect(page.getByRole("region", { name: "Conflict 1", exact: true })).toBeVisible();
  await expect(page.getByRole("complementary")).toBeHidden();
  await expect(page.getByRole("button", { name: "Abort", exact: true })).toBeVisible();

  const several = await shop.open(
    { "a.ts": ends("one", "two"), "b.ts": "b\n" },
    { "a.ts": ends("feat one", "feat two"), "b.ts": "feat b\n" },
  );
  several.git("checkout", "-q", "main");
  several.commit({ "a.ts": ends("main one", "main two"), "b.ts": "main b\n" });
  several.git("checkout", "-q", "feat");
  merge(several);
  await page.getByRole("button", { name: "2 files in conflict. Resolve" }).click();
  const list = page.getByRole("complementary", { name: "Files in conflict" });
  await expect(page.getByText("Conflict 1 of 2")).toBeVisible();
  await list.getByRole("button", { name: "Conflict 2 in a.ts" }).click();
  await expect(page.getByText("Conflict 2 of 2")).toBeVisible();
});
