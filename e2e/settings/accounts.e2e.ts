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
  await expect(page.getByText("Primary", { exact: true })).toBeVisible();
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
  const primary = page.locator("[data-row]").filter({ has: page.getByText("Primary", { exact: true }) });
  // It was the first thing here that could run AI, so it runs it everywhere.
  await expect(primary).toContainText("work");
  await expect.poll(config).toContain('account = "work"');
  await page.getByRole("button", { name: "Make Claude Code primary" }).click();
  await expect.poll(config).not.toContain('account = "work"');

  await scope.click();
  // With no primary of its own it isn't listed: typing finds it.
  await expect(page.getByRole("option")).toHaveText(["Everywhere"]);
  await page.getByRole("combobox", { name: "Find a scope" }).fill(repo.name);
  await page.getByRole("option", { name: repo.name }).click();
  await expect(primary).toContainText("Claude Code");
  await page.getByRole("button", { name: "Make work primary" }).click();
  await expect(primary).toContainText("work");
  await expect.poll(config).toContain('account = "work"');
  await scope.click();
  await expect(page.getByRole("option")).toHaveText(["Everywhere", `${repo.name}Repository`]);
  // Focus is in the list's own field before the key is pressed: Esc closes the list, not Settings.
  await expect(page.getByRole("combobox", { name: "Find a scope" })).toBeFocused();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Follow everywhere" }).click();
  await expect(primary).toContainText("Claude Code");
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

test("a key alone is an account with its own model, and a review picks it for itself", async ({ nit, shop, page }) => {
  const config = () => readFileSync(join(nit.configDir, "config.toml"), "utf8");
  await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const review = page.url();
  await page.goto(`${nit.url}/settings?page=ai`);
  const add = async (name: string, fill: () => Promise<void>) => {
    await page.getByRole("button", { name: "Add account" }).click();
    await page.getByRole("combobox", { name: "Runs on" }).click();
    await page.getByRole("option", { name: "An API key alone" }).click();
    await page.getByRole("textbox", { name: "Account name" }).fill(name);
    await fill();
    await page.getByRole("button", { name: "Add account" }).click();
    await expect(page.getByRole("button", { name: `Remove ${name}` })).toBeVisible();
  };
  // Nothing else here can run AI, so the first is primary. Its key says whose it is.
  await add("gpt", async () => {
    await page.getByLabel("API key", { exact: true }).fill(`sk-proj-${"o".repeat(24)}`);
    await expect(page.getByRole("combobox", { name: "Provider" })).toContainText("OpenAI");
  });
  await expect.poll(config).toContain('account = "gpt"');
  const rowOf = (name: string) =>
    page.locator("[data-row]").filter({ has: page.getByRole("button", { name: `Remove ${name}` }) });
  await expect(rowOf("gpt")).toContainText("Pick a model");

  // A server of your own wants an address, and may want no key.
  await add("local", async () => {
    await page.getByRole("combobox", { name: "Provider" }).click();
    await page.getByRole("option", { name: "Another server" }).click();
    await page.getByRole("textbox", { name: "Address" }).fill("http://127.0.0.1:9/v1");
  });
  expect(config()).toContain('url = "http://127.0.0.1:9/v1"');
  const model = page.getByRole("textbox", { name: "Model" }).last();
  await model.fill("qwen");
  await model.press("Enter");
  await expect.poll(config).toContain('model = "qwen"');
  await expect(rowOf("local")).not.toContainText("Pick a model");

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
  await expect(runs).toContainText("gpt · primary");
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
  await page.getByRole("option", { name: "gpt · primary" }).click();
  await expect(runs).toContainText("gpt · primary");

  // Taken out while primary: nit chooses again, rather than AI staying off.
  await page.goto(`${nit.url}/settings?page=ai`);
  await page.getByRole("button", { name: "Remove gpt" }).click();
  await expect.poll(config).not.toContain("gpt");
  await page.getByRole("button", { name: "Remove local" }).click();
  await expect.poll(config).not.toContain("[accounts");
});
