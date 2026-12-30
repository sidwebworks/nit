import { expect, fileRow, lines, test } from "../test.ts";

const base = {
  "src/pay.ts": lines(400, (n) => `pay ${n}`),
  "src/refund.ts": "refund\n",
  "docs/pay.md": "Cards\n",
};
const feat = {
  "src/pay.ts": lines(400, (n) => (n === 2 || n === 390 ? `paid ${n}` : `pay ${n}`)),
  "src/refund.ts": "refund in cents\n",
  "docs/pay.md": "Cards and cash\n",
};

test("Overview lists each file with what changed in it, says which you viewed, and opens the one you pick", async ({
  shop,
  page,
}) => {
  await shop.open(base, feat);
  await page.getByRole("tab", { name: "Overview" }).click();
  const list = page.getByRole("region", { name: "Review effort" });
  await expect(list.getByRole("button", { name: /^docs\/pay\.md, \+1 −1/ })).toBeVisible();
  await list.getByRole("button", { name: /^src\/refund\.ts, \+1 −1/ }).click();

  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("refund.ts");
  await page.getByRole("button", { name: "Viewed", exact: true }).click();
  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(list.getByRole("button", { name: /^src\/refund\.ts, \+1 −1.*viewed$/ })).toBeVisible();
});

test("a larger change is listed by its parts, which open to their files, and what only needs a skim comes after the code", async ({
  shop,
  page,
}) => {
  const files = (text: string) =>
    Object.fromEntries([
      ...Array.from({ length: 8 }, (_, i) => [`packages/pay/src/${i}.ts`, `${text} ${i}\n`]),
      ...Array.from({ length: 6 }, (_, i) => [`packages/cart/src/${i}.ts`, `${text} ${i}\n`]),
      ["packages/cart/README.md", `${text}\n`],
    ]);
  await shop.open(files("old"), files("new"));
  await page.getByRole("tab", { name: "Overview" }).click();
  const list = page.getByRole("region", { name: "Review effort" });
  const cart = list.getByRole("button", { name: /^cart, 12 lines, 0 of 6 files viewed$/ });
  await expect(list.getByRole("button", { name: /^pay, 16 lines, 0 of 8 files viewed$/ })).toBeVisible();
  const code = list.getByRole("region", { name: "Code" });
  await expect(code.getByRole("button", { name: /^packages\/cart/ })).toHaveCount(0);

  // By the keys: down from the first part, right to open, left to close.
  await list.getByRole("button", { name: /^pay, / }).press("ArrowDown");
  await page.keyboard.press("ArrowRight");
  await expect(cart).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("ArrowLeft");
  await expect(cart).toHaveAttribute("aria-expanded", "false");

  await cart.click();
  await expect(list.getByRole("button", { name: /^packages\/cart\/src\/0\.ts, \+1 −1/ })).toBeVisible();

  const skim = list.getByRole("region", { name: "Skim" });
  await expect(skim.getByRole("button", { name: /^packages\/cart\/README\.md, \+1 −1/ })).toBeVisible();

  // A whole part ticked off from here, and back.
  await list.getByRole("checkbox", { name: "Viewed cart" }).click();
  await expect(list.getByRole("button", { name: /^cart, 12 lines, 6 of 6 files viewed$/ })).toBeVisible();
  await list.getByRole("checkbox", { name: "Viewed cart" }).click();
  await expect(cart).toBeVisible();
});

test("a file others lean on is first to read, says why, and its description never hides the way in", async ({
  shop,
  github,
  page,
}) => {
  github.description = lines(120, (n) => `Paragraph ${n}.\n`);
  await shop.open(
    {
      "src/pay.ts": "export function chargeCard(amount: number) {\n  return amount;\n}\n",
      "src/checkout.ts": 'import { chargeCard } from "./pay";\n\nexport const total = chargeCard(5);\n',
      "src/apple.ts": "apple\n",
    },
    {
      "src/pay.ts": "export function chargeCard(amount: number, currency: string) {\n  return amount;\n}\n",
      "src/apple.ts": lines(30, (n) => `apple ${n}`),
    },
  );
  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(
    page
      .getByRole("region", { name: "Look closely" })
      .getByRole("button", { name: /^src\/pay\.ts, .*2 places use chargeCard/ }),
  ).toBeAttached();

  // The description is far taller than the pane, and the button is in sight all the same.
  await page.getByRole("button", { name: /^Start reading/ }).click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("pay.ts");
});

test("a press on the minimap beside a diff goes to that part of the file", async ({ shop, page }) => {
  await shop.open(base, feat);
  await fileRow(page, "pay.ts").click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("pay.ts");
  await page.getByRole("button", { name: "More for this file" }).click();
  await page.getByRole("menuitem", { name: /Show the whole file/ }).click();
  // Two changes, each with its removed and its added line.
  await expect(page.locator("[data-minimap] > span")).toHaveCount(4);

  const at = await page.evaluate(() => {
    const box = document.querySelector("[data-minimap]")?.getBoundingClientRect();
    return box ? { x: box.x + box.width / 2, y: box.bottom - 4 } : null;
  });
  await page.evaluate((to: { x: number; y: number } | null) => {
    const minimap = document.querySelector("[data-minimap]");
    const press: PointerEventInit = {
      bubbles: true,
      button: 0,
      pointerId: 1,
      ...(to ? { clientX: to.x, clientY: to.y } : {}),
    };
    try {
      minimap?.dispatchEvent(new PointerEvent("pointerdown", press));
    } catch {
      // No real pointer to capture: the press has scrolled by then.
    }
    return null;
  }, at);
  await expect(page.locator('[data-line="390"][data-line-type="change-addition"]')).toBeVisible();
});

test("Overview says GitHub didn't answer, not that there is no pull request, and asks again", async ({
  shop,
  github,
  page,
}) => {
  const repo = shop.repo(base, feat);
  github.down = true;
  await shop.review(repo);
  await page.getByRole("tab", { name: "Overview" }).click();
  await expect(page.getByRole("heading", { name: "GitHub didn't answer" })).toBeVisible();

  github.down = false;
  github.description = "Totals are in cents.";
  await page.getByRole("button", { name: "Try again" }).click();

  await expect(page.getByRole("region", { name: "Description" })).toContainText("Totals are in cents.");
});

test("a removed line's symbol is the one picked in the outline", async ({ shop, page }) => {
  await shop.open(
    { "pay.ts": "export function pay() {\n  return 1;\n}\n\nexport function refund() {\n  return 2;\n}\n" },
    { "pay.ts": "export function pay() {\n  return 1;\n}\n\nexport function refund() {\n  return 3;\n}\n" },
  );
  await page.locator('[data-line="6"][data-line-type="change-deletion"]').click();

  await expect(page.locator('[data-symbol="refund"][aria-current="true"]')).toBeVisible();
});

test("comments stay on their lines in every frame of a scroll", async ({ shop, github, page }) => {
  const repo = shop.repo(
    { "src/pay.ts": lines(300, (n) => `pay ${n}`) },
    { "src/pay.ts": lines(300, (n) => (n % 3 ? `pay ${n}` : `paid ${n}`)) },
  );
  for (const line of [30, 60, 63, 120, 180])
    github.threads.push({
      id: `t${line}`,
      path: "src/pay.ts",
      line,
      body: "Which pay?\n\nIt reads twice.",
      author: "ann",
    });
  await shop.review(repo);
  await expect(page.locator("[data-minimap] > .rounded-full.bg-accent-ink")).toHaveCount(5);

  // After each painted frame, how far every comment on screen is from the place its line keeps for it.
  const seen = await page.evaluate(
    () =>
      new Promise<{ checked: number; off: number }>((done) => {
        const code = document.querySelector<HTMLElement>("[data-diff-scroll]");
        const painted = new MessageChannel();
        let [frame, checked, off] = [0, 0, 0];
        painted.port1.onmessage = () => {
          const places = [...document.querySelectorAll<HTMLElement>("main [slot^='annotation']")]
            .map((slot) => slot.firstElementChild?.getBoundingClientRect())
            .filter((r) => r?.height);
          const tops = [...document.querySelectorAll<HTMLElement>("[data-message-layer] > div")]
            .filter((m) => m.offsetHeight)
            .map((m) => m.getBoundingClientRect().top);
          for (const top of tops) {
            checked++;
            if (!places.some((p) => p && Math.abs(p.top - top) <= 1)) off++;
          }
          if (frame === 120) done({ checked, off });
        };
        const step = () => {
          frame++;
          code?.scrollBy({ top: frame <= 60 ? 60 : -60, behavior: "instant" });
          painted.port2.postMessage(null);
          if (frame < 120) requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      }),
  );
  expect(seen.checked).toBeGreaterThan(60);
  expect(seen.off).toBe(0);
});

test("the commits are listed down to the base, each with the lines it changed", async ({ shop, page }) => {
  await shop.open(base, feat);
  await page.getByRole("tab", { name: /^Commits/ }).click();
  const commits = page.getByRole("region", { name: "Commits" });
  await expect(commits).toContainText("1 commit not on main yet", { useInnerText: true });
  await expect(commits.getByRole("listitem").first()).toContainText("+4");
  await expect(commits).toContainText("Starts from main");
});

test("a commit says what it is for and what it did to each file, and one of them opens in the review", async ({
  shop,
  page,
}) => {
  const repo = await shop.open({ "a.ts": "a\n", "b.ts": "b\n" }, { "a.ts": "a\naa\n" });
  repo.git("checkout", "-q", "feat");
  repo.commit({ "b.ts": "b\nbb\n" });
  repo.git("commit", "-q", "--amend", "-m", "Second thing", "-m", "The first left **b** behind.");
  await page.reload();
  await page.getByRole("tab", { name: /^Commits/ }).click();

  const commits = page.getByRole("region", { name: "Commits" });
  const detail = commits.getByRole("complementary");
  await expect(detail.getByRole("heading", { name: "Second thing" })).toBeVisible();
  await expect(detail).toContainText("The first left b behind.");
  await expect(detail.getByText("bb", { exact: true })).toBeVisible();
  await detail.getByRole("button", { name: /^b\.ts \+/ }).click();
  await expect(detail.getByText("bb", { exact: true })).toHaveCount(0);

  await detail.getByRole("button", { name: "Open in the review" }).click();
  await expect(page.getByRole("navigation", { name: "File path" })).toContainText("b.ts");
});

test("a merged branch is listed beside the branch's own commits, and its merge leads to both", async ({
  shop,
  page,
}) => {
  const repo = await shop.open(base, feat);
  repo.git("checkout", "-q", "-b", "side");
  repo.commit({ "side.ts": "side\n" });
  repo.git("checkout", "-q", "feat");
  repo.git("merge", "-q", "--no-ff", "-m", "Joins side", "side");
  await page.getByRole("tab", { name: /^Commits/ }).click();

  const commits = page.getByRole("region", { name: "Commits" });
  await expect(commits).toContainText("3 commits not on main yet", { useInnerText: true });
  await commits.getByRole("button", { name: /Joins side/ }).click();
  const detail = commits.getByRole("complementary");
  await expect(detail).toContainText("A merge: it changes nothing of its own.");
  await detail.getByRole("button", { name: repo.git("rev-parse", "--short=7", "side").trim() }).click();
  await expect(detail.getByText("side", { exact: true }).last()).toBeVisible();
  await expect(detail.getByRole("button", { name: /^side\.ts \+/ })).toBeVisible();
});

test("the line the cursor is on says who last changed it, and leads to that commit", async ({ shop, page }) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "a\naa\n" });
  await expect(page.getByText("aa", { exact: true })).toBeVisible();
  const status = page.getByRole("contentinfo");
  for (let i = 0; i < 2; i++) await page.keyboard.press("ArrowDown");
  const line = status.getByRole("button", { name: /ago|just now/ });
  await expect(line).toBeVisible();
  await line.click();
  await page
    .getByRole("dialog", { name: /^Commit / })
    .getByRole("button", { name: "Show in Commits" })
    .click();
  await expect(page.getByRole("region", { name: "Commits" })).toContainText("1 commit");
});

test("on the Overview the keys of a file do nothing, and Settings still opens and closes back to it", async ({
  shop,
  page,
}) => {
  await shop.open(base, feat);
  const overview = page.getByRole("tab", { name: "Overview" });
  await overview.click();
  await page.keyboard.press("v");
  await expect(
    page.getByRole("region", { name: "Review effort" }).getByRole("button", { name: /viewed$/ }),
  ).toHaveCount(0);

  await page.keyboard.press("ControlOrMeta+,");
  await expect(page.getByRole("textbox", { name: "Search settings" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("textbox", { name: "Search settings" })).toBeHidden();
  await expect(overview).toHaveAttribute("aria-selected", "true");
});

test("a commit of a thousand files draws those in view, and the last once you scroll to it", async ({ shop, page }) => {
  const files = (text: string) =>
    Object.fromEntries(Array.from({ length: 1000 }, (_, i) => [`f${String(i).padStart(4, "0")}.ts`, text]));
  await shop.review(shop.repo(files("a\n"), files("b\n")));
  await page.getByRole("tab", { name: /^Commits/ }).click();
  const list = page.getByRole("region", { name: "Files", exact: true });
  await expect(list).toContainText("f0000.ts");
  const drawn = await page.evaluate(() => document.querySelectorAll('section[aria-label="Files"] li').length);
  expect(drawn).toBeLessThan(100);

  // Scrolled until it is at the end: the list knows its full height a frame after its first rows.
  await page.evaluate(async () => {
    const box = document.querySelector('section[aria-label="Files"]')?.parentElement;
    for (let frame = 0; frame < 300 && !box?.textContent?.includes("f0999.ts"); frame++) {
      box?.scrollTo(0, box.scrollHeight);
      await new Promise(requestAnimationFrame);
    }
    return null;
  });
  await expect(list).toContainText("f0999.ts");
});
