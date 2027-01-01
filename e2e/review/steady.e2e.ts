import type { Page } from "@playwright/test";
import { expect, lines, newLine, test } from "../test.ts";

const pay = (n: number) => `export const pay${n} = ${n};`;
const base = { "src/pay.ts": lines(1200, pay), "src/refund.ts": "refund\n" };
const feat = {
  "src/pay.ts": lines(1200, (n) => (n === 300 || n === 1100 ? `export const paid${n} = ${n * 2};` : pay(n))),
  "src/refund.ts": "refund in cents\n",
};

/**
 * Every answer takes a moment, and the `late` ones longer: what isn't waited for or kept a place
 * moves the page. `late` is matched against a request's address, or a WebSocket request's op.
 */
const slowly = async (page: Page, late: RegExp) => {
  const pause = (asked: string) => new Promise((resolve) => setTimeout(resolve, late.test(asked) ? 200 : 20));
  await page.route(/\/api\/v1\//, async (route) => {
    await pause(route.request().url());
    await route.continue();
  });
  await page.routeWebSocket(/\/api\/v1\/events$/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage(async (message) => {
      const frame = JSON.parse(String(message));
      if (frame.type === "request") await pause(frame.op);
      server.send(message);
    });
  });
};

/** How far things have moved on the page since it opened, as the browser counts it, and what did. */
const shifts = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<{ total: number; moved: string[] }>((done) => {
        type Shift = PerformanceEntry & { value: number; sources: { node: Node | null }[] };
        const seen: Shift[] = [];
        const watch = new PerformanceObserver((list) => seen.push(...(list.getEntries() as Shift[])));
        watch.observe({ type: "layout-shift", buffered: true });
        // Long enough for the last answers a page draws from.
        setTimeout(() => {
          watch.disconnect();
          done({
            total: Math.round(seen.reduce((sum, s) => sum + s.value, 0) * 1000) / 1000,
            moved: seen
              .filter((s) => s.value > 0.0005)
              .flatMap((s) => s.sources.map(({ node }) => (node?.textContent ?? "").slice(0, 40))),
          });
        }, 1_000);
      }),
  );

const STILL = { total: 0, moved: [] };

test("nothing moves as a review you were in opens again, on its Overview or a file with comments", async ({
  shop,
  github,
  page,
}) => {
  const repo = shop.repo(base, feat);
  github.description = "**Totals** round once.\n\n```ts\nconst total: number = 1;\n```";
  github.threads.push({
    id: "t1",
    path: "src/pay.ts",
    line: 300,
    body: "Which pay?\n\nIt reads twice.",
    author: "ann",
  });
  await shop.review(repo);
  const review = await page.evaluate(() => location.origin + location.pathname);
  await slowly(page, /rating|github|pull/);

  await page.goto(`${review}?panel=pr`);
  await expect(page.getByRole("region", { name: "Review effort" })).toContainText("refund.ts");
  expect(await shifts(page)).toEqual(STILL);

  await page.goto(`${review}?file=src/pay.ts&line=300`);
  await expect(page.locator("[data-message-layer]")).toContainText("It reads twice.");
  expect(await shifts(page)).toEqual(STILL);
});

test("nothing moves as home opens, whatever is waiting for your review", async ({ shop, github, nit, page }) => {
  const repo = shop.repo(base, feat);
  github.waiting.push({ number: 21, title: "Totals round to cents" });
  await shop.review(repo);
  await page.goto(nit.url);
  // nit keeps what it read for 30 seconds, and a test before this one may have opened the Launchpad.
  await page.getByRole("button", { name: /^Refresh/ }).click();
  const waiting = page.getByRole("button", { name: /Totals round to cents #21/ });
  await expect(waiting).toBeVisible();

  // What Refresh found is there on the next load too.
  await page.goto(nit.url);
  await expect(waiting).toBeVisible();

  // As the first time: nothing in the browser to draw it from.
  await page.evaluate(
    () =>
      new Promise<null>((done, fail) => {
        const opening = indexedDB.open("nit");
        opening.onerror = () => fail(opening.error);
        opening.onsuccess = () => {
          const clearing = opening.result.transaction("queries", "readwrite");
          clearing.objectStore("queries").clear();
          clearing.oncomplete = () => done(null);
        };
      }),
  );
  await slowly(page, /waiting/);
  await page.goto(nit.url);
  await expect(waiting).toBeVisible();
  expect(await shifts(page)).toEqual(STILL);
});

test("a link to a folded line has it on screen from the first frame with code", async ({ shop, page }) => {
  await shop.open(base, feat);
  const review = await page.evaluate(() => location.origin + location.pathname);
  await slowly(page, /file|symbols/);
  // After each painted frame with code in it, whether line 600 is one on screen.
  await page.addInitScript(() => {
    const frames: boolean[] = [];
    Object.assign(window, { frames });
    const painted = new MessageChannel();
    painted.port1.onmessage = () => {
      const code = document.querySelector("[data-diff-scroll]");
      const root = code?.querySelector("diffs-container")?.shadowRoot;
      if (!code || !root?.querySelector("[data-line]")) return;
      const line = root.querySelector('[data-additions] [data-line="600"]')?.getBoundingClientRect();
      const box = code.getBoundingClientRect();
      frames.push(!!line && line.top >= box.top && line.bottom <= box.bottom);
    };
    const step = () => {
      painted.port2.postMessage(null);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
  await page.goto(`${review}?file=src/pay.ts&line=600`);
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("pay.ts");
  await expect(newLine(page, 600)).toBeVisible();
  const frames = await page.evaluate(() => (window as unknown as { frames: boolean[] }).frames);
  expect(frames.length).toBeGreaterThan(0);
  expect(frames).not.toContain(false);
});

/** Notes what `say` reads from the page after each painted frame, once until it changes. */
const noteFrames = (page: Page, say: string) =>
  page.evaluate((say) => {
    const read = new Function(`return ${say}`) as () => string;
    const noted: string[] = [];
    Object.assign(window, { noted });
    const painted = new MessageChannel();
    painted.port1.onmessage = () => {
      const now = read();
      if (now !== noted.at(-1)) noted.push(now);
    };
    const step = () => {
      painted.port2.postMessage(null);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
    return null;
  }, say);
const noted = (page: Page) => page.evaluate(() => (window as unknown as { noted: string[] }).noted);

test("a file opened for the first time is drawn once, with what changed inside its lines marked", async ({
  shop,
  page,
}) => {
  const names = Array.from({ length: 9 }, (_, i) => `src/part${i}.ts`);
  const part = (total: string) =>
    `export function sum(a: number) {\n  const ${total} = a + 1;\n  return ${total};\n}\n`;
  await shop.open(
    Object.fromEntries(names.map((n) => [n, part("total")])),
    Object.fromEntries(names.map((n) => [n, part("amount")])),
  );
  await expect(newLine(page, 2)).toBeVisible();
  await slowly(page, /never/);
  await noteFrames(
    page,
    `(() => {
      const root = document.querySelector("[data-diff-scroll] diffs-container")?.shadowRoot;
      const path = document.querySelector('nav[aria-label="File path"]')?.textContent;
      return [path, root?.querySelectorAll("[data-line]").length, root?.querySelectorAll("[data-diff-span]").length].join(" ");
    })()`,
  );
  // Neither the next file nor the one before, which nit has read ahead.
  await page.getByRole("treeitem", { name: /part5/ }).click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("part5.ts");
  await expect.poll(async () => (await noted(page)).length).toBeGreaterThan(1);
  await new Promise((resolve) => setTimeout(resolve, 300));
  const frames = await noted(page);
  expect(frames).toHaveLength(2);
  expect(frames[1]).toMatch(/part5\.ts.* 8 [1-9]/);
});

test("Settings opens over a review drawn, with nothing coming in after", async ({ shop, page }) => {
  await shop.open(base, feat);
  // Its answers are asked for once the page has nothing better to do.
  const isAsked = () =>
    page.evaluate(() => performance.getEntriesByType("resource").some((r) => /settings\/github/.test(r.name)));
  await expect.poll(isAsked).toBe(true);
  await slowly(page, /auth|account/);
  await noteFrames(
    page,
    `document.querySelector('[role="dialog"][aria-label="Settings"], [role="dialog"]')?.textContent.slice(0, 400) ?? ""`,
  );
  await page.keyboard.press("ControlOrMeta+,");
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect((await noted(page)).filter(Boolean)).toHaveLength(1);
});

test("the go-to box doesn't shrink and grow again while its first search is on the way", async ({ shop, page }) => {
  await shop.open(base, feat);
  await slowly(page, /files|search|definition/);
  await page.keyboard.press("ControlOrMeta+k");
  const list = page.locator("#palette-list");
  await expect(list).toBeVisible();
  // Each height it is painted at, once until it changes.
  await page.evaluate(() => {
    const heights: number[] = [];
    Object.assign(window, { heights });
    const painted = new MessageChannel();
    painted.port1.onmessage = () => {
      const height = document.querySelector<HTMLElement>("#palette-list")?.offsetHeight;
      if (height && height !== heights.at(-1)) heights.push(height);
    };
    const step = () => {
      painted.port2.postMessage(null);
      requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
    return null;
  });
  await page.getByRole("combobox").fill("pay1");
  await expect(list).toContainText("In the code");
  const heights = await page.evaluate(() => (window as unknown as { heights: number[] }).heights);
  expect(heights.length).toBeLessThanOrEqual(2);
});

for (const isWrapped of [false, true])
  test(`the folded lines' row and the code stay put as a big file opens, blame on${isWrapped ? " and long lines wrapped" : ""}`, async ({
    shop,
    nit,
    page,
  }) => {
    // Big enough to be drawn from the patch first, and once more when its text is read.
    const top = `${lines(19_000, pay)}const STEPS = [\n${lines(40, (n) => `  "step ${n}",`)}`;
    // Of every length, so blame comes at the end of a line with room for it and of one without.
    const long = lines(30, (n) => `  "${"wide ".repeat(8 + n * 2)}",`);
    await shop.open({ "src/steps.ts": `${top}];\n` }, { "src/steps.ts": `${top}${long}];\n` });
    const review = await page.evaluate(() => location.origin + location.pathname);
    await page.goto(`${nit.url}/settings?page=diff`);
    const on = ["Inline blame", "Sticky scroll", ...(isWrapped ? ["Wrap long lines"] : [])];
    for (const name of on) {
      const control = page.getByRole("switch", { name });
      if ((await control.getAttribute("aria-checked")) !== "true") await control.click();
      await expect(control).toBeChecked();
    }
    // After each painted frame, where each of these is that wasn't there the frame before.
    await page.addInitScript(() => {
      const places = new Map<string, Set<string>>();
      const isBlamed = { now: false };
      Object.assign(window, { places, isBlamed });
      const note = (name: string, at: Element | null | undefined) => {
        const box = at?.getBoundingClientRect();
        if (!box?.height) return;
        const seen = places.get(name) ?? new Set();
        places.set(name, seen.add([box.left, box.top, box.height].map(Math.round).join()));
      };
      const painted = new MessageChannel();
      painted.port1.onmessage = () => {
        const root = document.querySelector("[data-diff-scroll] diffs-container")?.shadowRoot;
        note("words", root?.querySelector("[data-separator-first] [data-unmodified-lines]"));
        note("scope", document.querySelector('button[title="Go to STEPS"]'));
        for (const side of ["deletions", "additions", "unified"])
          for (const row of root?.querySelectorAll(`[data-${side}] [data-line]`) ?? [])
            note(`${side} ${row.getAttribute("data-line")} ${row.getAttribute("data-line-type")}`, row);
        if (root?.querySelector("[data-nit-blame]")) isBlamed.now = true;
      };
      const step = () => {
        painted.port2.postMessage(null);
        requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    });
    await slowly(page, /file|symbols|authors|blame/);
    await page.goto(`${review}?file=src/steps.ts`);
    await page.waitForFunction(() => (window as unknown as { isBlamed: { now: boolean } }).isBlamed.now);
    await expect(page.getByRole("button", { name: /^Show more lines above/ }).first()).toBeVisible();
    await expect(page.getByRole("button", { name: "const STEPS = [" })).toBeVisible();
    await new Promise((resolve) => setTimeout(resolve, 500));
    const places = await page.evaluate(() =>
      [...(window as unknown as { places: Map<string, Set<string>> }).places].map(([name, at]) => [name, [...at]]),
    );
    expect(places.map(([name]) => name)).toEqual(expect.arrayContaining(["words", "scope"]));
    expect(places.filter(([, at]) => (at?.length ?? 0) > 1)).toEqual([]);
  });
