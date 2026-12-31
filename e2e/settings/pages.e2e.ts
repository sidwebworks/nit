import { expect, test } from "../test.ts";

test("a link into Settings opens at its page alone, and a page you pick starts at its top", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=languages`);
  const heading = (name: string) => page.getByRole("heading", { level: 2, name });
  const listed = (name: string) => page.getByRole("button", { name, exact: true });
  const main = page.getByRole("main").last();

  await expect(heading("Languages")).toBeVisible();
  await expect(listed("Languages")).toHaveAttribute("aria-current", "page");
  await expect(heading("Appearance")).toHaveCount(0);

  await listed("Diff").click();
  await expect(heading("Diff")).toBeVisible();
  await expect(heading("Languages")).toHaveCount(0);
  await expect(listed("Diff")).toHaveAttribute("aria-current", "page");

  await heading("Diff").hover();
  await page.mouse.wheel(0, 2_000);
  await expect.poll(() => main.evaluate((m) => m.scrollTop)).toBeGreaterThan(0);
  await listed("Appearance").click();
  await expect(heading("Appearance")).toBeVisible();
  expect(await main.evaluate((m) => m.scrollTop)).toBe(0);

  // A search reaches every page.
  await page.getByRole("textbox", { name: "Search settings" }).fill("minimap");
  await expect(heading("Diff")).toBeVisible();
});

test("an old Language servers link opens Languages", async ({ shop, nit, page }) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=language-servers`);
  await expect(page.getByRole("heading", { level: 2, name: "Languages" })).toBeVisible();
});

test("Languages filters its languages by how their server is doing", async ({ shop, nit, page }) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=languages`);
  await expect(page.getByRole("heading", { level: 2, name: "Languages" })).toBeVisible();
  await expect(page.getByRole("button", { name: "TypeScript, JavaScript settings" })).toBeVisible();
  const tiles = () => page.getByRole("button", { name: / settings$/ }).count();
  const all = await tiles();
  let sum = 0;
  for (const state of ["Not installed", "Ready", "Off", "No server"]) {
    await page.getByRole("button", { name: state, exact: true }).click();
    sum += await tiles();
  }
  expect(sum).toBe(all);
  // Every language nit reads is listed, a server or none: YAML has no server and is there.
  await page.getByRole("button", { name: "No server", exact: true }).click();
  await expect(page.getByRole("button", { name: "YAML settings" })).toBeVisible();
  await page.getByRole("button", { name: "All", exact: true }).click();
  expect(await tiles()).toBe(all);
});

test("old Connections and Security links open Plugins, Connections in the GitHub drawer", async ({
  shop,
  nit,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const heading = (name: string) => page.getByRole("heading", { level: 2, name });

  await page.goto(`${nit.url}/settings?page=connections`);
  await expect(page.getByRole("dialog", { name: "GitHub" }).getByText("Connection", { exact: true })).toBeVisible();

  await page.goto(`${nit.url}/settings?page=security`);
  await expect(heading("Plugins")).toBeVisible();
  await expect(page.getByRole("heading", { level: 3, name: "Security" })).toBeVisible();
});

test("a reload in Settings opens on Settings, with no review before it, and stays as the review comes in", async ({
  shop,
  page,
}) => {
  const repo = shop.repo({ "pay.ts": "pay\n" }, { "pay.ts": "paid\n" });
  await shop.review(repo);
  const review = await page.evaluate(() => location.origin + location.pathname);
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  // The review is read over the page's connection: its requests wait there.
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage(async (message) => {
      const frame = JSON.parse(String(message));
      if (frame.type === "request" && String(frame.op).startsWith("review.")) await held;
      server.send(message);
    });
  });

  await page.goto(`${review}?file=pay.ts&panel=settings&page=diff`);
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings.getByRole("button", { name: /^Diff/ })).toHaveAttribute("aria-current", "page");
  await page.evaluate(() => {
    const dialog = document.querySelector('[role="dialog"]');
    if (!dialog) throw new Error("the settings dialog is missing");
    dialog.toggleAttribute("data-first", true);
  });

  answer();
  await expect(page.locator("[data-diff-scroll]")).toHaveCount(1);
  await expect(page.locator('[role="dialog"][data-first]')).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await expect(page.locator("[data-diff-scroll]")).toBeVisible();
});
