import type { Page } from "@playwright/test";
import { expect, lines, newLine, type Shop, test } from "../test.ts";

/** A review of two long files, on the second, picked with j as you would from the file list. */
async function onSecondFile(shop: Shop, page: Page) {
  await shop.open({ "a.ts": "x\n", "b.ts": "y\n" }, { "a.ts": lines(400), "b.ts": lines(400) });
  await page.keyboard.press("j");
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("b.ts");
  await expect(newLine(page, 1)).toBeVisible();
}

/** The comment being written: the status bar says which line you are on too. */
const beingWritten = (page: Page) => page.getByRole("group", { name: "Comment draft" });

const scroller = (page: Page) =>
  page.evaluate(() => {
    const s = document.querySelector("[data-diff-scroll]");
    if (!s) throw new Error("the diff scroller is missing");
    const box = s.getBoundingClientRect();
    return { top: s.scrollTop, height: s.clientHeight, from: box.top, to: box.bottom };
  });

test("on a Mac, after j, Ctrl+F and Ctrl+B page through the diff, and Ctrl+D and Ctrl+U go half a page", async ({
  shop,
  page,
}) => {
  // The page asks the browser which system it is on, so this runs the same on Linux.
  await page.addInitScript(() => Object.defineProperty(navigator, "platform", { get: () => "MacIntel" }));
  await onSecondFile(shop, page);
  const top = async () => (await scroller(page)).top;
  const { height } = await scroller(page);

  await page.keyboard.press("Control+f");
  await expect.poll(top).toBeGreaterThan(height * 0.7);
  expect(await top()).toBeLessThan(height);
  await page.keyboard.press("Control+b");
  await expect.poll(top).toBe(0);

  await page.keyboard.press("Control+d");
  await expect.poll(top).toBeGreaterThan(height * 0.3);
  expect(await top()).toBeLessThan(height * 0.6);
  await page.keyboard.press("Control+u");
  await expect.poll(top).toBe(0);
});

test("Space and Page Down page the diff too, and ↓ goes on from the code you paged to", async ({ shop, page }) => {
  await onSecondFile(shop, page);
  const top = async () => (await scroller(page)).top;
  const { height } = await scroller(page);

  await page.keyboard.press("Space");
  await expect.poll(top).toBeGreaterThan(height * 0.7);
  await page.keyboard.press("Shift+Space");
  await expect.poll(top).toBe(0);

  await page.keyboard.press("PageDown");
  await page.keyboard.press("PageDown");
  await expect.poll(top).toBeGreaterThan(height * 1.4);
  const paged = await top();
  await page.keyboard.press("ArrowDown");
  // The line ↓ lands on is in sight: the diff didn't go back up to where the cursor was before.
  const line = page.locator("[data-additions] [data-line][data-selected-line]");
  await expect(line).toBeVisible();
  const box = await line.boundingBox();
  if (!box) throw new Error("the selected line has no box");
  const view = await scroller(page);
  expect(box.y).toBeGreaterThan(view.from);
  expect(box.y + box.height).toBeLessThan(view.to);
  expect(await top()).toBe(paged);
});

test("after scrolling with the mouse, Space goes on from the code on screen, not back to the cursor", async ({
  shop,
  page,
}) => {
  await onSecondFile(shop, page);
  const top = async () => (await scroller(page)).top;
  const { height, from } = await scroller(page);
  await page.mouse.move(700, from + height / 2);
  await page.mouse.wheel(0, 2000);
  await expect.poll(top).toBeGreaterThan(1500);
  const wheeled = await top();

  await page.keyboard.press("Space");
  await expect.poll(top).toBeGreaterThan(wheeled + height * 0.7);
});

test("Space and Shift+Space page a file opened outside the review", async ({ shop, page }) => {
  await shop.open({ "long.ts": lines(400), "a.ts": "x\n" }, { "long.ts": lines(400), "a.ts": "y\n" });
  const url = new URL(page.url());
  url.search = "?open=long.ts";
  await page.goto(url.toString());
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("long.ts");
  await expect(page.locator('[data-line="1"]')).toBeVisible();
  const top = async () => (await scroller(page)).top;
  const { height } = await scroller(page);

  await page.keyboard.press("Space");
  await expect.poll(top).toBeGreaterThan(height * 0.7);
  await page.keyboard.press("Shift+Space");
  await expect.poll(top).toBe(0);
});

test("lines added above what you read leave it where it was on screen, though the cursor and the comment in focus are elsewhere", async ({
  shop,
  page,
}) => {
  const changed = (n: number) => (n % 5 ? `line ${n}` : `line ${n} changed`);
  const repo = await shop.open({ "long.ts": lines(400) }, { "long.ts": lines(400, changed) });
  await expect(newLine(page, 1)).toBeVisible();
  await page.keyboard.press("c");
  await page.keyboard.type("Why every fifth?");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.getByRole("button", { name: /^Add to review/ })).toBeHidden();
  await expect(page.getByText("Why every fifth?").first()).toBeVisible();
  const { height, from } = await scroller(page);
  await page.mouse.move(700, from + height / 2);
  await page.mouse.wheel(0, 3000);
  await expect.poll(async () => (await scroller(page)).top).toBeGreaterThan(2500);
  /** Where the row of an old line is on screen: its number is the same before and after. */
  const placeOf = (line: number) =>
    page.evaluate((line) => {
      const row = document
        .querySelector("diffs-container")
        ?.shadowRoot?.querySelector(`[data-deletions] [data-line="${line}"]`);
      return row ? Math.round(row.getBoundingClientRect().top) : null;
    }, line);
  const { top } = await scroller(page);
  const lineHeight = 21;
  const reading = Math.round((top + height / 2) / lineHeight);
  await expect.poll(() => placeOf(reading)).not.toBe(null);
  const before = await placeOf(reading);

  repo.write({ "long.ts": `${lines(20, (n) => `new ${n}`)}${lines(400, changed)}` });
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByText("+100").first()).toBeVisible();
  await expect.poll(() => placeOf(reading)).toBe(before);
});

/** The composer's place on screen, with the code it is in. */
async function composerInView(page: Page) {
  const composer = page.getByRole("textbox", { name: "Comment" });
  await expect(composer).toBeVisible();
  const box = await composer.boundingBox();
  if (!box) throw new Error("the composer has no box");
  const view = await scroller(page);
  return box.y > view.from && box.y + box.height < view.to;
}

test("after scrolling with the mouse, c comments on the line under the pointer, not one far above", async ({
  shop,
  page,
}) => {
  await onSecondFile(shop, page);
  const top = async () => (await scroller(page)).top;
  const { height, from } = await scroller(page);
  await page.mouse.move(900, from + height / 2);
  await page.mouse.wheel(0, 2000);
  await expect.poll(top).toBe(2000);
  const under = await page.evaluate(
    ({ x, y }) => {
      const diff = document.querySelector("diffs-container");
      const rows = diff?.shadowRoot?.querySelectorAll<HTMLElement>("[data-line]");
      if (!rows) throw new Error("the diff rows are missing");
      const row = [...rows].find((r) => {
        const box = r.getBoundingClientRect();
        return x >= box.left && x <= box.right && y >= box.top && y < box.bottom;
      });
      return row?.getAttribute("data-line") ?? null;
    },
    { x: 900, y: from + height / 2 },
  );
  await page.keyboard.press("c");
  expect(await composerInView(page)).toBe(true);
  await expect(beingWritten(page).getByText(`Line ${under}`, { exact: true })).toBeVisible();
});

test("a click on code is where c comments, and a line you picked by its number comes back into view for it", async ({
  shop,
  page,
}) => {
  await onSecondFile(shop, page);
  await newLine(page, 12).click();
  await page.keyboard.press("c");
  await expect(beingWritten(page).getByText("Line 12", { exact: true })).toBeVisible();
  await page.keyboard.press("Escape");

  await newLine(page, 8, "number").click();
  const { height, from } = await scroller(page);
  await page.mouse.move(900, from + height / 2);
  await page.mouse.wheel(0, 2000);
  await expect.poll(async () => (await scroller(page)).top).toBeGreaterThan(1500);
  await page.keyboard.press("c");
  await expect(beingWritten(page).getByText("Line 8", { exact: true })).toBeVisible();
  expect(await composerInView(page)).toBe(true);
});

test("a file opened outside the review stays open when the file list comes back beside it", async ({ shop, page }) => {
  await shop.open({ "long.ts": lines(40), "a.ts": "x\n" }, { "long.ts": lines(40), "a.ts": "y\n" });
  const url = new URL(page.url());
  url.search = "?open=long.ts";
  await page.goto(url.toString());
  const path = page.getByRole("navigation", { name: "File path" });
  await expect(path).toContainText("long.ts");
  await expect(page.locator('[data-line="1"]')).toBeVisible();

  await page.getByRole("button", { name: /^Hide the left pane/ }).click();
  await page.getByRole("button", { name: /^Show the left pane/ }).click();
  const row = page.getByRole("treeitem", { name: /a\.ts/ });
  await expect(row).toBeVisible();
  await expect(path).toContainText("long.ts");
  // Pressed, the same row does open its file.
  await row.click();
  await expect(path).toContainText("a.ts");
});

test("Settings puts the minimap and sticky scroll away, and the diff gets its scrollbar back", async ({
  shop,
  nit,
  page,
}) => {
  const pay = (last: string) => `export function pay() {\n${lines(400)}  return ${last};\n}\n`;
  await shop.review(shop.repo({ "pay.ts": pay("1") }, { "pay.ts": `${pay("2")}${lines(400)}` }));
  const review = await page.evaluate(() => location.origin + location.pathname);
  const minimap = page.locator("[data-minimap]");
  const pinned = page.locator(".sticky-scope");
  const scrollbar = () =>
    page.evaluate(() => {
      const scroll = document.querySelector("[data-diff-scroll]");
      if (!scroll) throw new Error("the diff scroller is missing");
      return getComputedStyle(scroll).scrollbarWidth;
    });
  const openInsidePay = async () => {
    await page.goto(`${review}?file=pay.ts`);
    await page.getByRole("button", { name: "More for this file" }).click();
    await page.getByRole("menuitem", { name: /Show the whole file/ }).click();
    await expect(newLine(page, 1)).toBeVisible();
    await page.evaluate(() => {
      const scroll = document.querySelector("[data-diff-scroll]");
      if (!scroll) throw new Error("the diff scroller is missing");
      scroll.scrollTop = 2_000;
      return null;
    });
  };

  await openInsidePay();
  await expect(pinned).toContainText("export function pay()");
  await expect(minimap).toBeVisible();
  expect(await scrollbar()).toBe("none");

  await page.goto(`${nit.url}/settings?page=diff`);
  for (const name of ["Minimap", "Sticky scroll"]) {
    // Saved before the page is left: a review opened first reads the settings as they were.
    const saved = page.waitForResponse((r) => r.url().endsWith("/settings/prefs") && r.ok());
    await page.getByRole("switch", { name }).click();
    await saved;
    await expect(page.getByRole("switch", { name })).toHaveAttribute("aria-checked", "false");
  }
  await openInsidePay();
  await expect.poll(async () => (await scroller(page)).top).toBeGreaterThan(1_000);
  await expect(minimap).toHaveCount(0);
  await expect(pinned).toHaveCount(0);
  expect(await scrollbar()).not.toBe("none");
});

test("showing the whole file takes away the name pinned over the folded lines above the change", async ({
  shop,
  page,
}) => {
  const pay = (last: string) => `export function pay() {\n${lines(400)}  return ${last};\n}\n`;
  await shop.review(shop.repo({ "pay.ts": pay("1") }, { "pay.ts": pay("2") }));
  await page.goto(`${await page.evaluate(() => location.origin + location.pathname)}?file=pay.ts`);
  const named = page.getByTitle("Go to pay");
  await expect(named).toBeVisible();

  await page.getByRole("button", { name: "More for this file" }).click();
  await page.getByRole("menuitem", { name: /Show the whole file/ }).click();
  await expect(newLine(page, 1)).toBeVisible();
  // Nothing is folded above line 1, and nothing is pinned at the top of the file.
  await expect(named).toHaveCount(0);
});
