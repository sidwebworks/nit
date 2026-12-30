import { expect, fileRow, test } from "../test.ts";

test("a folder you closed stays closed when a commit adds a file to it", async ({ shop, page }) => {
  const repo = await shop.open(
    { "src/money/total.ts": "a\n", "README.md": "hi\n" },
    { "src/money/total.ts": "a\nb\n", "src/money/tax.ts": "c\n", "README.md": "hi there\n" },
  );
  const folder = fileRow(page, "src/money");
  await folder.click();
  await expect(folder).toHaveAttribute("aria-expanded", "false");

  repo.commit({ "src/money/fees.ts": "d\n" }, "Fees");
  await shop.refresh();

  await expect(page.getByText("0 of 4 viewed")).toBeVisible();
  await expect(folder).toHaveAttribute("aria-expanded", "false");
  await expect(fileRow(page, "fees.ts")).toBeHidden();
});

test("a file clicked while the list is still scrolling opens", async ({ shop, page }) => {
  const many = Object.fromEntries(
    Array.from({ length: 80 }, (_, i) => [`file-${String(i).padStart(2, "0")}.ts`, "a\n"]),
  );
  await shop.open({ "read.me": "a\n" }, many);
  const list = await fileRow(page, "file-05.ts").boundingBox();
  if (!list) throw new Error("file-05.ts has no box");

  await page.mouse.move(list.x + 40, list.y + list.height / 2);
  // The list has moved and come to rest, and still counts as scrolling for a moment.
  const stillScrolling = () =>
    page.evaluate(async () => {
      const owner = [...document.querySelectorAll("*")].find((e) =>
        e.shadowRoot?.querySelector("[data-file-tree-virtualized-scroll]"),
      );
      const tree = owner?.shadowRoot;
      if (!tree) throw new Error("the file tree's shadow root is missing");
      const list = tree.querySelector("[data-file-tree-virtualized-scroll]");
      if (!list) throw new Error("the file tree's scroll container is missing");
      let before = 0;
      while (list.scrollTop === 0 || list.scrollTop !== before) {
        before = list.scrollTop;
        await new Promise(requestAnimationFrame);
      }
      return !!tree.querySelector("[data-is-scrolling]");
    });
  // On a busy machine the moment can be over before it is read: the list is scrolled again.
  let scrolling = false;
  for (let turn = 0; turn < 8 && !scrolling; turn++) {
    await page.mouse.wheel(0, turn % 2 ? -200 : 400);
    scrolling = await stillScrolling();
  }
  expect(scrolling).toBe(true);
  await page.mouse.down();
  await page.mouse.up();

  // The row that scrolled under the pointer is the file on screen.
  const path = page.getByRole("navigation", { name: "File path" });
  await expect(path).not.toHaveText("file-00.ts");
  await expect(path).not.toHaveText("file-05.ts");
});

test("folding a folder leaves the open file marked, and turns no arrow but its own", async ({ shop, page }) => {
  await shop.open(
    { "a/one.ts": "a\n", "b/two.ts": "a\n", "c/three.ts": "a\n", "c/four.ts": "a\n" },
    { "a/one.ts": "b\n", "b/two.ts": "b\n", "c/three.ts": "b\n", "c/four.ts": "b\n" },
  );
  const open = fileRow(page, "three.ts");
  await open.click();
  await expect(open).toHaveAttribute("aria-selected", "true");
  await page.evaluate(() => {
    const seen: string[] = [];
    (window as { turned?: string[] }).turned = seen;
    for (const e of document.querySelectorAll("*"))
      e.shadowRoot?.addEventListener(
        "transitionrun",
        (event) => {
          const { propertyName, target } = event as TransitionEvent;
          if (propertyName === "transform")
            seen.push(
              (target as Element).closest<HTMLElement>("[data-item-path]")?.getAttribute("data-item-path") ?? "",
            );
        },
        true,
      );
    return true;
  });

  const folder = fileRow(page, "a");
  await folder.click();

  await expect(folder).toHaveAttribute("aria-expanded", "false");
  await expect(folder).toHaveAttribute("aria-selected", "false");
  await expect(open).toHaveAttribute("aria-selected", "true");
  // The arrow's transition starts on the frame after the click.
  await expect.poll(() => page.evaluate(() => (window as { turned?: string[] }).turned ?? [])).toEqual(["a/"]);
});
