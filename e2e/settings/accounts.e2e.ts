import { chmodSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
  const open = page.getByRole("button", { name: "Add account" });
  const fill = async (name: string, key: string) => {
    await page.getByRole("textbox", { name: "Account name" }).fill(name);
    await page.getByLabel("API key", { exact: true }).fill(key);
    await page.getByRole("button", { name: "Add account" }).click();
  };
  const form = page.getByRole("form", { name: "Add an account" });
  const add = async (name: string, key: string) => {
    await open.click();
    await form.getByRole("button", { name: "API key" }).click();
    await fill(name, key);
    await expect(form).toBeHidden();
    await expect(open).toBeFocused();
  };

  // The form shows once asked for. One that isn't a key is refused, and nothing is written.
  await expect(page.getByText("No other accounts")).toBeVisible();
  await expect(form).toBeHidden();
  await open.click();
  await expect(page.getByRole("textbox", { name: "Account name" })).toBeFocused();
  await form.getByRole("button", { name: "API key" }).click();
  await fill("acme", "not-a-key");
  await expect(page.getByText("That isn't an Anthropic API key")).toBeVisible();
  await page.getByRole("textbox", { name: "Account name" }).fill("my work");
  await expect(page.getByText("Use letters, digits, - and _.")).toBeVisible();
  await expect(open).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(form).toBeHidden();
  expect(config()).not.toContain("[accounts");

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

/** A Claude Code whose login is done once `finish` exists, as the person that file names. */
const CLAUDE = `#!/bin/sh
who="$CLAUDE_CONFIG_DIR/who"
case "$1 $2" in
  "auth status")
    if [ -f "$who" ]; then printf '{"loggedIn":true,"email":"%s"}' "$(cat "$who")"; else echo '{"loggedIn":false}'; fi ;;
  "auth login")
    echo $$ > "$HOME/login-pid"
    while [ ! -f "$HOME/finish" ]; do sleep 0.05; done
    cp "$HOME/finish" "$who" ;;
  "auth logout") rm -f "$who" ;;
esac
`;

test("an account signs in through the agent's own login, is offered to a repository, and goes with its login", async ({
  nit,
  shop,
  page,
}) => {
  const claude = join(nit.binDir, "claude");
  writeFileSync(claude, CLAUDE);
  chmodSync(claude, 0o755);
  const at = (file: string) => join(nit.home, file);
  const config = () => readFileSync(join(nit.configDir, "config.toml"), "utf8");
  const isRunning = () => {
    try {
      return process.kill(Number(readFileSync(at("login-pid"), "utf8")), 0);
    } catch {
      return false;
    }
  };
  const repo = await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=ai`);
  const signIn = page.getByRole("button", { name: "Sign in with Claude Code" });
  const waiting = page.getByText("Finish signing in in your browser.");

  // Cancelled: the login is stopped, and there is no account.
  await page.getByRole("button", { name: "Add account" }).click();
  await page.getByRole("textbox", { name: "Account name" }).fill("work");
  await signIn.click();
  await expect(waiting).toBeVisible();
  await expect.poll(isRunning).toBe(true);
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(waiting).toBeHidden();
  await expect.poll(isRunning).toBe(false);
  expect(config()).not.toContain("[accounts");

  await signIn.click();
  await expect(waiting).toBeVisible();
  writeFileSync(at("finish"), "me@acme.com");
  const row = page.locator("[data-row]").filter({ has: page.getByRole("button", { name: "Remove work" }) });
  await expect(row).toContainText("me@acme.com");
  expect(config()).toContain('signed-in-as = "me@acme.com"');
  const folder = at("data/accounts/work");
  expect(config()).toContain(folder);

  // The repository reviews with it, and then as every other one does.
  const scope = page.getByRole("combobox", { name: "Whose choices" });
  const option = page.getByRole("option", { name: repo.name });
  await scope.click();
  // With no choices of its own it isn't listed: typing finds it.
  await expect(page.getByRole("option")).toHaveText(["Everywhere"]);
  await page.getByRole("combobox", { name: "Find a scope" }).fill(repo.name);
  await option.click();
  const runs = page.getByRole("combobox", { name: "Run AI with" });
  await runs.click();
  await page.getByRole("option", { name: "work · Claude Code" }).click();
  await expect.poll(config).toContain('account = "work"');
  await scope.click();
  await expect(page.getByRole("option")).toHaveText(["Everywhere", `${repo.name}Repository`]);
  // Focus is in the list's own field before the key is pressed: Esc closes the list, not Settings.
  await expect(page.getByRole("combobox", { name: "Find a scope" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-row]").filter({ hasText: "Reviews run on" })).toContainText("Claude Code");
  await runs.click();
  await page.getByRole("option", { name: "Same as everywhere" }).click();
  await expect.poll(config).not.toContain('account = "work"');

  // Its folder signed in as someone else: said, and taken as it is once you say so.
  writeFileSync(join(folder, "who"), "you@acme.com");
  await page.reload();
  await expect(row).toContainText("Set up for me@acme.com, but its folder is signed in as you@acme.com");
  await row.getByRole("button", { name: "Use you@acme.com" }).click();
  await expect(row).not.toContainText("Set up for");
  expect(config()).toContain('signed-in-as = "you@acme.com"');

  await row.getByRole("button", { name: "Remove work" }).click();
  await expect(row).toBeHidden();
  expect(existsSync(folder)).toBe(false);
  for (const file of [claude, at("finish"), at("login-pid")]) rmSync(file);
});
