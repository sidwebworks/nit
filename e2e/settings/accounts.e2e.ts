import { chmodSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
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
    await page.getByRole("textbox", { name: "API key", exact: true }).fill(key);
    await page.getByRole("button", { name: "Add account" }).click();
  };
  const form = page.getByRole("dialog", { name: "Add account" });
  const withKey = async () => {
    await form.getByRole("button", { name: "More options" }).click();
    await form.getByRole("group", { name: "Sign in with" }).getByRole("button", { name: "API key" }).click();
  };
  const add = async (name: string, key: string) => {
    await open.click();
    await withKey();
    await fill(name, key);
    await expect(form).toBeHidden();
    await expect(open).toBeFocused();
  };

  // The form shows once asked for. One that isn't a key is refused, and nothing is written.
  await expect(form).toBeHidden();
  await open.click();
  await expect(page.getByRole("textbox", { name: "Account name" })).toBeFocused();
  await withKey();
  await fill("acme", "not-a-key");
  await expect(page.getByText("That isn't an Anthropic API key")).toBeVisible();
  await page.getByRole("textbox", { name: "Account name" }).fill("my work");
  await expect(page.getByText("Use letters, digits, - and _.")).toBeVisible();
  await expect(form.getByRole("button", { name: "Add account" })).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(form).toBeHidden();
  expect(config()).not.toContain("[accounts");

  const keys = { acme: `sk-ant-${"a".repeat(24)}`, globex: `sk-ant-${"g".repeat(24)}` };
  for (const [name, key] of Object.entries(keys)) {
    await add(name, key);
    await expect(page.getByRole("button", { name: `Configure ${name}` })).toBeVisible();
    expect(config()).toContain(`[accounts.${name}]`);
    expect(config()).not.toContain(key);
    expect(keychain()).toContain(key);
  }

  await remove(page, "acme");
  await expect(page.getByRole("button", { name: "Configure acme" })).toBeHidden();
  expect(config()).not.toContain("acme");
  expect(keychain()).not.toContain(keys.acme);
  expect(keychain()).toContain(keys.globex);
  // A new key takes the old one's place.
  const replaced = `sk-ant-${"n".repeat(24)}`;
  const globex = await configure(page, "globex");
  await globex.getByLabel(/^API key/).fill(replaced);
  await globex.getByRole("button", { name: "Save" }).click();
  await expect.poll(keychain).toContain(replaced);
  expect(keychain()).not.toContain(keys.globex);
  await page.keyboard.press("Escape");
  await remove(page, "globex");
  await expect(page.getByRole("button", { name: "Configure globex" })).toBeHidden();
});

/** An account's drawer, opened from its row. */
const configure = async (page: Page, name: string) => {
  await page.getByRole("button", { name: `Configure ${name}` }).click();
  return page.getByRole("dialog", { name, exact: true });
};

/** Takes an account out in its drawer: the button asks first. */
const remove = async (page: Page, name: string) => {
  const drawer = await configure(page, name);
  await drawer.getByRole("button", { name: "Remove account" }).click();
  await drawer.getByRole("button", { name: `Remove ${name}?` }).click();
  await expect(drawer).toBeHidden();
};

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
  const row = page.locator("[data-row]").filter({ has: page.getByRole("button", { name: "Configure work" }) });
  await expect(row).toContainText("me@acme.com");
  expect(config()).toContain('signed-in-as = "me@acme.com"');
  const folder = at("data/accounts/work");
  expect(config()).toContain(folder);

  // The repository reviews with it, and then as every other one does.
  const scope = page.getByRole("combobox", { name: "Whose choices" });
  const choice = (name: string) => page.getByRole("radio", { name, exact: true });
  const choose = (name: string) =>
    page
      .locator("label")
      .filter({ has: choice(name) })
      .click();
  // It was the first thing here that could run AI, so it runs it everywhere.
  await expect(choice("work")).toBeChecked();
  await expect.poll(config).toContain('account = "work"');
  await choose("Claude Code");
  await expect.poll(config).not.toContain('account = "work"');

  await scope.click();
  // With no primary of its own it isn't listed: typing finds it.
  await expect(page.getByRole("option")).toHaveText(["Everywhere"]);
  await page.getByRole("combobox", { name: "Find a scope" }).fill(repo.name);
  await page.getByRole("option", { name: repo.name }).click();
  await expect(choice("Same as everywhere")).toBeChecked();
  await choose("work");
  await expect(choice("work")).toBeChecked();
  await expect.poll(config).toContain('account = "work"');
  await scope.click();
  await expect(page.getByRole("option")).toHaveText(["Everywhere", `${repo.name}Repository`]);
  // Focus is in the list's own field before the key is pressed: Esc closes the list, not Settings.
  await expect(page.getByRole("combobox", { name: "Find a scope" })).toBeFocused();
  await page.keyboard.press("Escape");
  await choose("Same as everywhere");
  await expect(choice("Same as everywhere")).toBeChecked();
  await expect.poll(config).not.toContain('account = "work"');

  // Its folder signed in as someone else: said, and taken as it is once you say so.
  writeFileSync(join(folder, "who"), "you@acme.com");
  await page.reload();
  await expect(row).toContainText("Signed in as someone else");
  const drawer = await configure(page, "work");
  await expect(drawer).toContainText("Set up for me@acme.com, but its folder is signed in as you@acme.com");
  await drawer.getByRole("button", { name: "Use you@acme.com" }).click();
  await expect(drawer).not.toContainText("Set up for");
  await page.keyboard.press("Escape");
  await expect(row).toContainText("you@acme.com");
  expect(config()).toContain('signed-in-as = "you@acme.com"');

  await remove(page, "work");
  await expect(row).toBeHidden();
  expect(existsSync(folder)).toBe(false);
  for (const file of [claude, at("finish"), at("login-pid")]) rmSync(file);
});

test("a key alone is an account with its own model, and a review picks it for itself", async ({ nit, shop, page }) => {
  const config = () => readFileSync(join(nit.configDir, "config.toml"), "utf8");
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const review = page.url();
  await page.goto(`${nit.url}/settings?page=ai`);
  const add = async (name: string, fill: () => Promise<void>) => {
    await page.getByRole("main").getByRole("button", { name: "Add account" }).click();
    await page.getByRole("group", { name: "Runs on" }).getByRole("button", { name: "API key" }).click();
    await page.getByRole("textbox", { name: "Account name" }).fill(name);
    await fill();
    await page.getByRole("form", { name: "Add account" }).getByRole("button", { name: "Add account" }).click();
    await expect(page.getByRole("dialog", { name: "Add account" })).toBeHidden();
  };
  // Nothing else here can run AI, so the first is primary. Its key says whose it is.
  await add("gpt", async () => {
    await page.getByRole("textbox", { name: "API key", exact: true }).fill(`sk-proj-${"o".repeat(24)}`);
    await expect(page.getByRole("combobox", { name: "Provider" })).toContainText("OpenAI");
  });
  await expect.poll(config).toContain('account = "gpt"');
  const rowOf = (name: string) =>
    page.locator("[data-row]").filter({ has: page.getByRole("button", { name: `Configure ${name}` }) });
  // It can't run without a model, so its drawer opens on that.
  const drawer = (name: string) => page.getByRole("dialog", { name, exact: true });
  await expect(drawer("gpt")).toContainText("In use");
  await page.keyboard.press("Escape");
  await expect(drawer("gpt")).toBeHidden();
  await expect(rowOf("gpt")).toContainText("Needs a model");

  // A server of your own wants an address, and may want no key.
  await add("local", async () => {
    await page.getByRole("combobox", { name: "Provider" }).click();
    await page.getByRole("option", { name: "Another server" }).click();
    await page.getByRole("textbox", { name: "Address" }).fill("http://127.0.0.1:9/v1");
  });
  expect(config()).toContain('url = "http://127.0.0.1:9/v1"');
  const model = drawer("local").getByRole("textbox", { name: "Model" });
  await model.fill("qwen");
  await model.press("Enter");
  await expect.poll(config).toContain('model = "qwen"');
  await drawer("local").getByRole("button", { name: "Use this account" }).click();
  await expect.poll(config).toContain('account = "local"');
  await expect(drawer("local")).toContainText("In use");
  await page.keyboard.press("Escape");
  await expect(drawer("local")).toBeHidden();
  await expect(rowOf("local")).not.toContainText("Needs a model");
  await page
    .locator("label")
    .filter({ has: page.getByRole("radio", { name: "gpt" }) })
    .click();
  await expect.poll(config).toContain('account = "gpt"');

  // In a review: its primary, until another is picked for it alone.
  const runs = page.getByRole("combobox", { name: "What runs AI in this review" });
  // The page puts back the pane it had once it is drawn, which undoes a click before that.
  const openPane = () =>
    expect(async () => {
      await page.getByRole("tab", { name: "AI", exact: true }).click();
      await expect(runs).toBeVisible({ timeout: 1000 });
    }).toPass();
  /** What the server would run a co-review of it on. */
  const provider = async () => {
    const id = new URL(review).pathname.split("/")[2];
    const answer = await page.request.get(new URL(`/api/v1/reviews/${id}/settings/repo`, review).href);
    return (await answer.json()).effective.provider;
  };
  await page.goto(review);
  await openPane();
  await expect(runs).toContainText("gpt · default");
  expect(await provider()).toBe("OpenAI's API");
  await runs.click();
  await page.getByRole("option", { name: "local" }).click();
  await expect(runs).toContainText("local");
  await expect.poll(provider).toBe("the model server");
  expect(config()).toContain('account = "gpt"');
  await page.reload();
  await openPane();
  await expect(runs).toContainText("local");
  await runs.click();
  await page.getByRole("option", { name: "gpt · default" }).click();
  await expect(runs).toContainText("gpt · default");

  // Taken out while primary: nit chooses again, rather than AI staying off.
  await page.goto(`${nit.url}/settings?page=ai`);
  await remove(page, "gpt");
  await expect.poll(config).not.toContain("gpt");
  await remove(page, "local");
  await expect.poll(config).not.toContain("[accounts");
});
