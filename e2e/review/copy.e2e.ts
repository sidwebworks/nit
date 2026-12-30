import { expect, lines, newLine, test } from "../test.ts";

test("copying lines dragged past the bottom of the screen copies every one, in order", async ({ shop, page }) => {
  await shop.open({ "total.ts": lines(300) }, { "total.ts": lines(300, (n) => `line ${n} changed`) });
  const from = await newLine(page, 3).boundingBox();
  if (!from) throw new Error("line 3 has no box");

  await page.mouse.move(from.x + 40, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 60, from.y + from.height * 2);
  // The rows above scroll away, and the diff draws the ones it reaches. Line 191 comes up to the
  // middle of the screen, since a drag held near an edge keeps scrolling; each turn of the wheel
  // lands before the next.
  const line191 = newLine(page, 191);
  const scrolled = () =>
    page.evaluate(() => {
      const scroll = document.querySelector("[data-diff-scroll]");
      if (!scroll) throw new Error("the diff scroller is missing");
      return scroll.scrollTop;
    });
  const box191 = async () => {
    const box = await line191.boundingBox();
    if (!box) throw new Error("line 191 has no box");
    return box;
  };
  while (!(await line191.isVisible()) || (await box191()).y > 450) {
    const before = await scrolled();
    await page.mouse.wheel(0, 300);
    await expect.poll(scrolled).toBeGreaterThan(before);
  }
  const to = await box191();
  await page.mouse.move(to.x + 80, to.y + to.height / 2);
  await page.mouse.up();
  await page.keyboard.press("ControlOrMeta+c");

  const copied = (await page.evaluate(() => navigator.clipboard.readText())).trimEnd().split("\n");
  expect(copied).toHaveLength(189);
  expect(copied[0]).toContain("line 3 changed");
  expect(copied.at(-1)).toContain("line 191 changed");
});
