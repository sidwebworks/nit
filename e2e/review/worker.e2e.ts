import { expect, test } from "../test.ts";

/**
 * The diff highlighter used to spawn a Web Worker for every review, even one whose only change is
 * a line, because the pool initialised on the first paint. nit patches @pierre/diffs to initialise
 * it lazily: a small review must draw no worker, and its diff must still arrive highlighted.
 */
test("a small review draws no diff worker and its change stays highlighted", async ({ shop, page }) => {
  await shop.open({ "a.ts": "const x = 1;\n" }, { "a.ts": "const x = 2;\n" });

  // No worker anywhere: the change is small, so it highlights in-page.
  await expect(page.workers()).toHaveLength(0);

  // And it is highlighted, not plain: the token spans carry the diff theme's colour variables.
  const tokens = page.locator("diffs-container");
  await expect(tokens).toHaveCount(1);
  await expect
    .poll(() =>
      tokens.evaluate((el) => {
        const root = (el as HTMLElement).shadowRoot;
        if (!root) return 0;
        return [...root.querySelectorAll("span[style]")].filter((s) =>
          (s.getAttribute("style") ?? "").includes("--diffs-token"),
        ).length;
      }),
    )
    .toBeGreaterThan(0);
});
