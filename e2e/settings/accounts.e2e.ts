import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("two API keys for one agent are two accounts, whose keys are in the keychain and never in config.toml", async ({
  nit,
  shop,
  page,
}) => {
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=ai`);
  const config = () => readFileSync(join(nit.configDir, "config.toml"), "utf8");
  const keychain = () => {
    const file = join(nit.home, "keychain", "secrets");
    return existsSync(file) ? readFileSync(file, "utf8") : "";
  };
  const add = async (name: string, key: string) => {
    await page.getByRole("textbox", { name: "Account name" }).fill(name);
    await page.getByLabel("API key", { exact: true }).fill(key);
    await page.getByRole("button", { name: "Add account" }).click();
  };
  const signIn = page.getByRole("combobox", { name: "Sign-in" });
  await signIn.click();
  await page.getByRole("option", { name: "API key" }).click();

  // One that isn't a key is refused, and nothing is written.
  await add("acme", "not-a-key");
  await expect(page.getByText("That isn't an Anthropic API key")).toBeVisible();

  const keys = { acme: `sk-ant-${"a".repeat(24)}`, globex: `sk-ant-${"g".repeat(24)}` };
  for (const [name, key] of Object.entries(keys)) {
    await add(name, key);
    await expect(page.getByRole("button", { name: `Remove ${name}` })).toBeVisible();
    expect(config()).toContain(`[accounts.${name}]`);
    expect(config()).not.toContain(key);
    expect(keychain()).toContain(key);
  }

  await page.getByRole("button", { name: "Remove acme" }).click();
  await expect(page.getByRole("button", { name: "Remove acme" })).toBeHidden();
  expect(config()).not.toContain("acme");
  expect(keychain()).not.toContain(keys.acme);
  expect(keychain()).toContain(keys.globex);
  await page.getByRole("button", { name: "Remove globex" }).click();
  await expect(page.getByRole("button", { name: "Remove globex" })).toBeHidden();
});
