import { expect, fileRow, lines, test } from "../test.ts";

const base = { "total.ts": lines(40), "tax.ts": lines(20) };
const feat = {
  "total.ts": lines(40, (n) => (n === 1 ? "line 1 rounds" : n === 30 ? "line 30 rounds" : `line ${n}`)),
  "tax.ts": lines(20, (n) => (n === 5 ? "line 5 by region" : `line ${n}`)),
};

test("z puts the review in focus mode, n and j move through it, and Esc brings the panels back", async ({
  shop,
  page,
}) => {
  await shop.open(base, feat);
  await expect(fileRow(page, "total.ts")).toBeVisible();

  await page.keyboard.press("z");
  await expect(page.getByRole("navigation", { name: "Files" })).toBeVisible();
  await expect(fileRow(page, "total.ts")).toBeHidden();
  await expect(page.getByRole("button", { name: /^Leave focus/ })).toBeVisible();
  await expect(page.getByText("File 1 of 2")).toBeVisible();
  await expect(page.getByText("Change 1 of 1")).toBeVisible();

  // tax.ts has one change: n goes on to the next file's first.
  await page.keyboard.press("n");
  await expect(page.getByText("File 2 of 2")).toBeVisible();
  await expect(page.getByText("Change 1 of 2")).toBeVisible();
  await page.keyboard.press("n");
  await expect(page.getByText("Change 2 of 2")).toBeVisible();
  await page.keyboard.press("j");
  await expect(page.getByText("File 1 of 2")).toBeVisible();

  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: /^Leave focus/ })).toBeHidden();
  await expect(fileRow(page, "total.ts")).toBeVisible();
});

test("Settings has the panes and focus mode: a pane put away stays so, and a review opens on the code alone", async ({
  shop,
  nit,
  page,
}) => {
  await shop.review(shop.repo(base, feat));
  const review = await page.evaluate(() => location.origin + location.pathname);
  const leave = page.getByRole("button", { name: /^Leave focus/ });
  const setting = (name: string) => page.getByRole("switch", { name });

  await page.goto(`${nit.url}/settings?page=appearance`);
  await setting("Left pane").click();
  await expect(setting("Left pane")).toHaveAttribute("aria-checked", "false");
  await setting("Open in focus mode").click();
  await expect(setting("Open in focus mode")).toHaveAttribute("aria-checked", "true");
  await page.goto(`${nit.url}/settings?page=appearance`);
  await expect(setting("Left pane")).toHaveAttribute("aria-checked", "false");
  await expect(setting("Open in focus mode")).toHaveAttribute("aria-checked", "true");

  // Focused from its first frame: no bar is there while it loads, only to go.
  const late = () => new Promise((resolve) => setTimeout(resolve, 1_500));
  await page.route(/\/api\/v1\//, async (route) => {
    await late();
    await route.continue();
  });
  // The review is read over the page's connection: what it asks there is as late.
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage(async (message) => {
      await late();
      server.send(message);
    });
  });
  await page.goto(review);
  const loading = await page.evaluate(() => ({
    isLoading: !!document.querySelector("[aria-busy], .first-frame"),
    hasBar: !!document.querySelector('[aria-label$="the left pane"], .first-frame:not([data-focus])'),
  }));
  expect(loading).toEqual({ isLoading: true, hasBar: false });
  await expect(leave).toBeVisible();
  await leave.click();
  await expect(leave).toBeHidden();
  await expect(fileRow(page, "total.ts")).toBeHidden();

  // An address that asks for a pane gets it.
  await page.goto(`${review}?panel=review`);
  await expect(page.getByRole("button", { name: "Hide the right pane" })).toBeVisible();
  await expect(leave).toBeHidden();
});
