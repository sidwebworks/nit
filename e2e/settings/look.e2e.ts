import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

/** An editor's extension with one theme, as VS Code keeps it. */
function installTheme(home: string) {
  const extension = join(home, ".vscode/extensions/acme.dusk-1.0.0");
  mkdirSync(extension, { recursive: true });
  const manifest = { contributes: { themes: [{ label: "Acme Dusk", uiTheme: "vs-dark", path: "./dusk.json" }] } };
  writeFileSync(join(extension, "package.json"), JSON.stringify(manifest));
  writeFileSync(
    join(extension, "dusk.json"),
    `{
      // As an editor's theme is written: with comments, and a comma too many.
      "colors": { "editor.background": "#102030", "editor.foreground": "#f0f0f0" },
      "tokenColors": [{ "scope": "keyword", "settings": { "foreground": "#ff00aa" } },],
    }`,
  );
}

test("a theme your editor has installed is picked by its name, and colours the page and the code from the first frame", async ({
  nit,
  shop,
  page,
}) => {
  installTheme(nit.home);
  const repo = await shop.open({ "a.ts": "const a = 1;\n" }, { "a.ts": "const a = 2;\n" });
  await page.goto(`${nit.url}/settings?page=appearance`);
  await page.getByRole("button", { name: "Dark", exact: true }).click();
  await page.getByRole("combobox", { name: "dark theme" }).click();
  await page.getByRole("option", { name: "Acme Dusk" }).click();
  const pageColour = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--page"));
  await expect.poll(pageColour).toBe("#102030");

  await shop.review(repo);
  expect(await pageColour()).toBe("#102030");
  const keyword = () =>
    page.evaluate(() => {
      const root = document.querySelector("[data-diff-scroll] diffs-container")?.shadowRoot;
      const word = [...(root?.querySelectorAll("[data-line] span") ?? [])].find((el) => el.textContent === "const");
      return word ? getComputedStyle(word).color : "none";
    });
  await expect.poll(keyword).not.toBe("none");
});

test("colour vision and reduced motion are on the page at once, and still after a reload", async ({
  nit,
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=appearance`);
  const look = () =>
    page.evaluate(() => {
      const { vision, motion } = document.documentElement.dataset;
      return `${vision} ${motion}`;
    });
  await page.getByRole("combobox", { name: "Colour vision" }).click();
  await page.getByRole("option", { name: "Red–green" }).click();
  await page.getByRole("switch", { name: "Reduce motion" }).click();
  await expect.poll(look).toBe("red-green less");
  await page.reload();
  await expect.poll(look).toBe("red-green less");
});

test("a setting's config key is a button that says what it copies", async ({ nit, shop, page }) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=appearance`);
  await expect(page.getByRole("button", { name: "Copy the config key appearance.theme" })).toHaveCount(1);
});
