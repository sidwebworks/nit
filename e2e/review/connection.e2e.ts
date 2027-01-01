import type { WebSocketRoute } from "@playwright/test";
import { expect, test } from "../test.ts";

test("while nit isn't answering, a card at the bottom centre of every screen says how to start it, until it answers", async ({
  shop,
  nit,
  page,
}) => {
  // The page's connection, which can be cut: the server itself is shared by the worker's tests.
  let isGone = false;
  const open: WebSocketRoute[] = [];
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    if (isGone) return void ws.close();
    ws.connectToServer();
    open.push(ws);
  });
  await shop.open({ "pay.ts": "pay\n" }, { "pay.ts": "paid\n" });
  const card = page.getByText("nit isn't answering");
  /** The page finds nit gone, and back. */
  const gone = async () => {
    isGone = true;
    await page.route(/\/api\//, (route) => route.abort());
    // A page left since has closed its own already.
    for (const ws of open.splice(0)) await ws.close().catch(() => {});
    await expect(card).toBeVisible({ timeout: 10_000 });
  };
  const back = async () => {
    isGone = false;
    await page.unroute(/\/api\//);
    await expect(card).toBeHidden({ timeout: 10_000 });
  };

  await gone();
  await expect(page.getByText("Run nit in a terminal to start it.")).toBeVisible();
  const box = await page.locator(".standing:has(.standing-card)").boundingBox();
  const bar = await page.locator("[data-foot-bar]").boundingBox();
  if (!box) throw new Error("the connection card has no box");
  if (!bar) throw new Error("the foot bar has no box");
  const width = await page.evaluate(() => innerWidth);
  expect(Math.abs(box.x + box.width / 2 - width / 2)).toBeLessThan(2);
  // Just above the status bar, and off it.
  expect(bar.y - box.y - box.height).toBeGreaterThan(0);
  expect(bar.y - box.y - box.height).toBeLessThan(40);
  await back();

  // Drawn first: a page that can't load at all for nit being gone says so in place of its card.
  await page.goto(`${nit.url}/settings?page=languages`);
  await expect(page.getByRole("heading", { level: 2, name: "Languages" })).toBeVisible();
  await gone();
  await back();
});
