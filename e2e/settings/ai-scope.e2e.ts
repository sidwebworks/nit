import { chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("an organization, a folder and a repository nit never reviewed each get a primary account of their own", async ({
  nit,
  shop,
  page,
}) => {
  const config = () => readFileSync(join(nit.configDir, "config.toml"), "utf8");
  // Both agents are on this machine: one that isn't has no row.
  const agents = ["claude", "codex"].map((name) => join(nit.binDir, name));
  for (const agent of agents) {
    writeFileSync(agent, "#!/bin/sh\n");
    chmodSync(agent, 0o755);
  }
  const repo = await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=ai`);
  const scope = page.getByRole("combobox", { name: "Whose choices" });
  const primary = page.locator("[data-row]").filter({ has: page.getByText("Primary", { exact: true }) });
  const pick = async (typed: string, option: string) => {
    await scope.click();
    await page.getByRole("combobox", { name: "Find a scope" }).fill(typed);
    await page.getByRole("option", { name: option, exact: true }).click();
  };
  const make = (name: string) => page.getByRole("button", { name: `Make ${name} primary` }).click();

  // An organization, from a review of one of its repositories.
  await pick("acm", "acme Organization");
  await make("Codex");
  await expect.poll(config).toContain('[repo."github.com/acme".ai]');

  // Its repository follows it, and says so until it has its own.
  await pick(repo.name, `${repo.name} Repository`);
  await expect(page.getByText("Follows acme.")).toBeVisible();
  await expect(primary).toContainText("Codex");
  await make("Claude Code");
  await expect(page.getByText("Has its own primary account, and doesn't follow acme.")).toBeVisible();

  await pick("vercel/next.js", "vercel/next.js Repository");
  await make("Codex");
  await expect.poll(config).toContain('[repo."github.com/vercel/next.js".ai]');

  // A folder that isn't there is refused, and saved once it is.
  await pick("~/work", "~/work Folder");
  await make("Codex");
  await expect(page.getByRole("alert")).toContainText("There is no folder ~/work");
  expect(config()).not.toContain("~/work");
  mkdirSync(join(nit.home, "work"));
  await make("Codex");
  await expect.poll(config).toContain('[repo."~/work".ai]');

  await scope.click();
  await expect(page.getByRole("option")).toHaveText([
    "Everywhere",
    "acmeOrganization",
    `${repo.name}Repository`,
    "vercel/next.jsRepository",
    "~/workFolder",
  ]);
  for (const agent of agents) rmSync(agent);
});
