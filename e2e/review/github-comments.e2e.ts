import { expect, lines, newLine, test } from "../test.ts";

// The pull request's newest commit is the one the review opened on; each test then commits three
// lines above line 20 here, as someone does who reviews with commits GitHub hasn't seen.
const total = lines(40);
const changed = lines(40, (n) => (n === 20 ? "line 20 rounds to cents" : `line ${n}`));
const threeAbove = lines(43, (n) => (n <= 3 ? `added ${n}` : n === 23 ? "line 20 rounds to cents" : `line ${n - 3}`));

test("a comment opens on an unchanged line expanded above the patch", async ({ shop, page }) => {
  await shop.open({ "total.ts": total }, { "total.ts": changed });
  await page.locator("[data-expand-down]").first().click();
  await newLine(page, 15, "number").click();
  await page.keyboard.press("c");
  await expect(page.getByRole("textbox", { name: "Comment" })).toBeFocused();
});

test("a GitHub comment moves down with its line when commits here add lines above it", async ({
  shop,
  github,
  page,
}) => {
  const repo = shop.repo({ "total.ts": total }, { "total.ts": changed });
  github.threads.push({ id: "t1", path: "total.ts", line: 20, body: "Round this to cents" });
  await shop.review(repo);
  const thread = page.getByRole("region", { name: "Review thread by ann" });
  await expect(thread).toBeVisible();

  repo.commit({ "total.ts": threeAbove }, "Three lines above");
  await shop.refresh();

  await expect(async () => {
    const [box, line, next] = await Promise.all([
      thread.boundingBox(),
      newLine(page, 23).boundingBox(),
      newLine(page, 24).boundingBox(),
    ]);
    if (!box || !line || !next) throw new Error("a comment or line has no box");
    expect(box.y).toBeGreaterThanOrEqual(line.y + line.height);
    expect(box.y + box.height).toBeLessThanOrEqual(next.y);
  }).toPass({ timeout: 10_000 });
});

test("a comment on a line the pull request also has is posted on the pull request's line", async ({
  shop,
  github,
  page,
}) => {
  const repo = await shop.open({ "total.ts": total }, { "total.ts": changed });
  repo.commit({ "total.ts": threeAbove }, "Three lines above");
  await shop.refresh();
  await expect(newLine(page, 23)).toContainText("line 20 rounds to cents");

  await newLine(page, 23, "number").click();
  await page.keyboard.press("c");
  await page.getByRole("textbox", { name: "Comment" }).fill("Use cents here");
  await page.getByRole("button", { name: /Comment now/ }).click();

  await expect(page.getByRole("heading", { name: "Comment posted" })).toBeVisible();
  const posted = github.threads.find((t) => t.body === "Use cents here");
  expect(posted).toMatchObject({ path: "total.ts", line: 20, side: "RIGHT" });
});

test("a file with a comment asks for no frames once nothing on it moves", async ({ shop, github, page }) => {
  const repo = shop.repo({ "total.ts": total }, { "total.ts": changed });
  github.threads.push({ id: "t1", path: "total.ts", line: 20, body: "Round this to cents" });
  await page.addInitScript(() => {
    const ask = window.requestAnimationFrame.bind(window);
    Object.assign(window, { asked: 0 });
    window.requestAnimationFrame = (run) => {
      (window as unknown as { asked: number }).asked++;
      return ask(run);
    };
  });
  await shop.review(repo);
  await expect(page.getByRole("region", { name: "Review thread by ann" })).toBeVisible();
  /** How many frames the page asks for in 400ms. */
  const asked = () =>
    page.evaluate(async () => {
      const page = window as unknown as { asked: number };
      const before = page.asked;
      await new Promise((done) => setTimeout(done, 400));
      return page.asked - before;
    });
  await expect.poll(asked).toBeLessThan(3);
});
