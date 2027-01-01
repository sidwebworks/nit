import { chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("an organization, a folder and a repository nit never reviewed each get an account of their own", async ({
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
  const pick = async (typed: string, option: string) => {
    await scope.click();
    await page.getByRole("combobox", { name: "Find a scope" }).fill(typed);
    await page.getByRole("option", { name: option, exact: true }).click();
  };
  const choose = (name: string) =>
    page
      .locator("label")
      .filter({ has: page.getByRole("radio", { name, exact: true }) })
      .click();

  // An organization, from a review of one of its repositories.
  await pick("acm", "acme Organization");
  await choose("Codex");
  await expect.poll(config).toContain('[repo."github.com/acme".ai]');

  // Its repository follows it, and says so until it has its own.
  await pick(repo.name, `${repo.name} Repository`);
  const same = page.getByRole("radio", { name: "Same as acme" });
  await expect(same).toBeChecked();
  await expect(page.locator("[data-row]").filter({ has: same })).toContainText("Codex");
  await choose("Claude Code");
  await expect(page.getByRole("radio", { name: "Claude Code", exact: true })).toBeChecked();

  await pick("vercel/next.js", "vercel/next.js Repository");
  await choose("Codex");
  await expect.poll(config).toContain('[repo."github.com/vercel/next.js".ai]');

  // A folder that isn't there is refused, and saved once it is.
  await pick("~/work", "~/work Folder");
  await choose("Codex");
  await expect(page.getByRole("alert")).toContainText("There is no folder ~/work");
  expect(config()).not.toContain("~/work");
  mkdirSync(join(nit.home, "work"));
  await choose("Codex");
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
