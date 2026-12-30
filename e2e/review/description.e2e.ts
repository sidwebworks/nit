import { expect, test } from "../test.ts";

const DESCRIPTION = [
  "Totals round to cents once, at the end.",
  "",
  "```text",
  `order total ${"-".repeat(40)}> round(cents) ${"-".repeat(40)}> invoice line, one per order`,
  "```",
  "",
  "```diff",
  "@@ -1,2 +1,2 @@",
  "-const total = lines.reduce((a, l) => a + round(l), 0);",
  "+const total = round(lines.reduce((a, l) => a + l, 0));",
  `+export const note = "${"a long line that wraps instead of running out of the panel ".repeat(3)}";`,
  " export default total;",
  "```",
].join("\n");

test("a description's diff block is coloured like the diff, and a wide block scrolls inside itself", async ({
  shop,
  github,
  page,
}) => {
  const repo = shop.repo({ "total.ts": "total\n" }, { "total.ts": "total in cents\n" });
  github.description = DESCRIPTION;
  await shop.review(repo);
  await page.getByRole("tab", { name: "Overview" }).click();
  const panel = page.getByRole("region", { name: "Overview" });
  await expect(panel).toContainText("Totals round to cents once, at the end.");

  const added = page.locator('pre.diff .line[data-kind="add"]');
  const removed = page.locator('pre.diff .line[data-kind="del"]');
  await expect(added).toHaveCount(2);
  await expect(removed).toHaveCount(1);
  await expect(page.locator('pre.diff .line[data-kind="context"]')).toHaveText("export default total;");

  // A long diff line wraps: its block never scrolls sideways.
  await expect(page.locator(".code-frame").nth(1)).not.toHaveAttribute("data-more-after");
  // Nothing in the panel runs past its edge: only a diagram scrolls, inside itself.
  expect(
    await page.evaluate(() => {
      let body = document.querySelector(".doc")?.parentElement;
      while (body && getComputedStyle(body).overflowY !== "auto") body = body.parentElement;
      return body ? body.scrollWidth - body.clientWidth : -1;
    }),
  ).toBe(0);

  // The wide block fades on the side that hides more: first the end, then, scrolled, the start.
  const wide = page.locator(".code-frame").first();
  await expect(wide).toHaveAttribute("data-more-after", "true");
  await page.evaluate(() => {
    const el = document.querySelector(".code-frame");
    if (el) el.scrollLeft = el.scrollWidth;
    return null;
  });
  await expect(wide).toHaveAttribute("data-more-before", "true");
  await expect(wide).not.toHaveAttribute("data-more-after");
});

test("a description is formatted the first time it's drawn, its code coloured", async ({ shop, github, page }) => {
  const repo = shop.repo({ "total.ts": "total\n" }, { "total.ts": "const total = 1;\n" });
  github.description = "**Totals** round once.\n\n```ts\nconst total: number = 1;\n```";
  await shop.review(repo);
  // What the panel shows in each frame from here on, each state once.
  await page.evaluate(() => {
    const states: string[] = [];
    Object.assign(window, { states });
    const look = () => {
      const panel = document.querySelector('section[aria-label="Overview"]');
      const state =
        panel &&
        `${panel.textContent?.includes("**Totals**") ? "as written" : "formatted"}, ${
          panel.querySelector('[data-code] [style*="--"]') ? "coloured" : "plain"
        }`;
      if (state && state !== states.at(-1)) states.push(state);
      requestAnimationFrame(look);
    };
    look();
    return null;
  });
  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(page.locator('section[aria-label="Overview"] [data-code]')).toBeVisible();
  expect(await page.evaluate(() => (window as unknown as { states: string[] }).states)).toEqual([
    "formatted, coloured",
  ]);
});

test("the line between two panes runs their whole height, beside a pinned header too", async ({
  shop,
  github,
  page,
}) => {
  const repo = shop.repo({ "total.ts": "total\n" }, { "total.ts": "total in cents\n" });
  github.description = DESCRIPTION;
  await shop.review(repo);
  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(page.getByRole("region", { name: "Overview" })).toBeVisible();

  // The pane's edge is what you drag: wherever a header lay over it, it couldn't be.
  const covered = await page.evaluate(() => {
    const el = document.querySelector('aside[aria-label="Files"]');
    if (!el) throw new Error("the Files pane is missing");
    const pane = el.getBoundingClientRect();
    const at = Array.from({ length: Math.floor(pane.height / 8) }, (_, i) => pane.top + 4 + i * 8);
    return at.filter((y) => !document.elementFromPoint(pane.right + 1, y)?.closest('[role="separator"]'));
  });
  expect(covered).toEqual([]);
});
