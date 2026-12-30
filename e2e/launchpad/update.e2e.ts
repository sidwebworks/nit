import type { Page, WebSocketRoute } from "@playwright/test";
import { expect, onRequest, test } from "../test.ts";

/**
 * A nit that found 99.0.0, and does with the update what the test says: `take` answers the page's
 * request for it, and `tell` says one of nit's events (`update-progress`, `update-failed`) on the
 * page's connection, as nit's server says them on its `nit` topic.
 */
async function offerUpdate(page: Page) {
  let connection: WebSocketRoute | null = null;
  let told = 0;
  const server = {
    posts: 0,
    take: () => {},
    tell: (event: object) =>
      connection?.send(JSON.stringify({ type: "event", topic: "nit", cursor: `test-${++told}`, event })),
  };
  await page.route(/\/api\/v1\/about(\?.*)?$/, async (route) => {
    const about = JSON.parse(await (await route.fetch()).text());
    await route.fulfill({ json: { ...about, latest: "99.0.0", install: "binary", update: null } });
  });
  await onRequest(page, "POST", "**/api/v1/updates", async (route) => {
    server.posts++;
    await new Promise<void>((done) => {
      server.take = done;
    });
    await route.fulfill({ json: { started: true } });
  });
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    ws.connectToServer();
    connection = ws;
  });
  return server;
}

test("a newer nit is offered in the page's bar, over nothing, and one press of Update is enough", async ({
  shop,
  nit,
  page,
}) => {
  await shop.review(shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" }));
  const server = await offerUpdate(page);
  await page.goto(nit.url);

  const badge = page.getByRole("button", { name: "Update", exact: true });
  await expect(badge).toBeVisible();
  await expect(page.getByText("nit 99.0.0 is out")).toBeHidden();
  await badge.click();
  await expect(page.getByRole("dialog", { name: "nit 99.0.0 is out" })).toBeVisible();

  await page.getByRole("button", { name: "Update and restart" }).click();
  const updating = page.getByRole("dialog", { name: "Updating to nit 99.0.0…" });
  await expect(updating).toBeVisible();
  // The server hasn't taken it yet: the page says it is updating, and asks once.
  await new Promise((resolve) => setTimeout(resolve, 1_000));
  await expect(updating).toBeVisible();
  expect(server.posts).toBe(1);

  server.take();
  server.tell({ type: "update-progress", stage: "download", done: 4 << 20, total: 18 << 20, since: Date.now() });
  await expect(page.getByRole("dialog", { name: "Downloading 4 of 18 MB" })).toBeVisible();
});

test("with the left pane closed, the update is still offered in the status bar", async ({ shop, page }) => {
  await offerUpdate(page);
  await shop.review(shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" }));
  await expect(page.getByRole("button", { name: "Update", exact: true })).toBeVisible();

  // The status bar has room for it.
  const foot = await page.evaluate(() => {
    const footer = document.querySelector("body footer");
    return footer ? footer.scrollWidth - footer.clientWidth : -1;
  });
  expect(foot).toBe(0);

  await page.getByRole("button", { name: /^Hide the left pane/ }).click();

  await page.getByRole("button", { name: "Update", exact: true }).click();
  await expect(page.getByRole("button", { name: "Update and restart" })).toBeVisible();
});

test("Settings says how an update it started goes, and why it failed", async ({ shop, nit, page }) => {
  await shop.review(shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" }));
  const server = await offerUpdate(page);
  await page.goto(`${nit.url}/settings?page=about`);

  await page.getByRole("button", { name: "Update to 99.0.0" }).click();
  await expect(page.getByText("Updating to nit 99.0.0…")).toBeVisible();
  server.take();
  server.tell({ type: "update-progress", stage: "install", done: 0, total: 0, since: Date.now() });
  await expect(page.getByText("Installing nit 99.0.0…")).toBeVisible();
  server.tell({ type: "update-failed", reason: "No connection to GitHub." });

  await expect(page.getByRole("alert")).toHaveText(/^No connection to GitHub\./, { timeout: 10_000 });
  await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
});
