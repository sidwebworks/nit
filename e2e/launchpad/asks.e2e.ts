import type { Page } from "@playwright/test";
import { expect, onRequest, problem, test } from "../test.ts";

/** What the page asks nit from now on, as "GET /api/v1/config", without which review it was about. */
async function asked(page: Page) {
  const all: string[] = [];
  await page.route(/\/api\/v1\//, async (route) => {
    const path = new URL(route.request().url()).pathname.replace(/^\/api\/v1\/reviews\/[^/]+/, "/api/v1/reviews/*");
    all.push(`${route.request().method()} ${path}`);
    await route.continue();
  });
  return all;
}

/** The frames the page sends on its connection (`/api/v1/events`), passed on to nit. */
async function framesSent(page: Page) {
  const frames: { type: string; topic?: string }[] = [];
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((message) => {
      frames.push(JSON.parse(String(message)));
      server.send(message);
    });
  });
  return frames;
}

/** Those asked for more than once: what a route loaded, its page must draw with. */
const twice = (all: string[]) =>
  [...new Set(all)].filter((one) => one.startsWith("GET") && all.filter((a) => a === one).length > 1);

test("home and Settings ask nit for each thing they show once", async ({ shop, nit, page }) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const row = page.locator(`a[href$="${new URL(page.url()).pathname}"]`);
  const all = await asked(page);
  await page.goto(nit.url);
  // Drawn as you rest on it: it is open already.
  await expect(row).toHaveAttribute("data-ready", "true");
  await new Promise((resolve) => setTimeout(resolve, 600));
  expect(twice(all)).toEqual([]);
  expect(all).toContain("GET /api/v1/launchpad");

  all.length = 0;
  await page.goto(new URL("/settings", nit.url).href);
  await expect(page.getByRole("heading", { name: "Appearance" }).first()).toBeVisible();
  await new Promise((resolve) => setTimeout(resolve, 600));
  expect(twice(all)).toEqual([]);
  expect(all).toContain("GET /api/v1/config");
});

test("a review that couldn't be archived stays listed, says why, and Try again archives it", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const row = page.locator(`a[href$="${new URL(page.url()).pathname}"]`);
  await page.goto(nit.url);
  let refusals = 1;
  await onRequest(page, "PUT", "**/api/v1/launchpad/*/archived", async (route) => {
    if (refusals-- > 0) await route.fulfill(problem(500, "The disk is full", "internal"));
    else await route.continue();
  });
  await row.hover();
  await page.keyboard.press("e");
  const said = page.locator(".toast").filter({ hasText: "The disk is full" });
  await expect(said).toBeVisible();
  await expect(row).toBeVisible();
  await said.getByText("Try again").click();
  await expect(row).toBeHidden();
});

test("a review drawn ahead of a click tells nit nothing until it is seen", async ({ shop, nit, page }) => {
  const repo = shop.repo({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await shop.review(repo);
  const review = page.url();
  await page.goto(nit.url);
  // The browser driver draws no page ahead: this is what such a page sees.
  await page.addInitScript(() => {
    const page = window as typeof window & { isAhead: boolean };
    page.isAhead = true;
    Object.defineProperty(document, "prerendering", { get: () => page.isAhead });
  });
  const all = await asked(page);
  const frames = await framesSent(page);
  await page.goto(review);
  await expect(page.locator("diffs-container").first()).toBeVisible();
  // The review is read over the page's connection; nothing else is said on it, nor sent.
  expect(all.filter((a) => !a.startsWith("GET"))).toEqual([]);
  expect(frames.filter((f) => f.type !== "request")).toEqual([]);

  await page.evaluate(() => {
    (window as typeof window & { isAhead: boolean }).isAhead = false;
    document.dispatchEvent(new Event("prerenderingchange"));
    return null;
  });
  await expect.poll(() => frames.some((f) => f.type === "presence")).toBe(true);
  await expect.poll(() => frames.some((f) => f.type === "subscribe" && f.topic?.startsWith("review:"))).toBe(true);
});
