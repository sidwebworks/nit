import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("an organization, a folder and a repository nit never reviewed each get AI choices of their own", async ({
  nit,
  shop,
  page,
}) => {
  const config = () => readFileSync(join(nit.configDir, "config.toml"), "utf8");
  const repo = await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  await page.goto(`${nit.url}/settings?page=ai`);
  const scope = page.getByRole("combobox", { name: "Whose choices" });
  const runs = page.getByRole("combobox", { name: "Run AI with" });
  const pick = async (typed: string, option: string) => {
    await scope.click();
    await page.getByRole("combobox", { name: "Find a scope" }).fill(typed);
    await page.getByRole("option", { name: option, exact: true }).click();
  };
  const runWith = async (name: string) => {
    await runs.click();
    await page.getByRole("option", { name, exact: true }).click();
  };

  // An organization, from a review of one of its repositories.
  await pick("acm", "acme Organization");
  await runWith("Codex");
  await expect.poll(config).toContain('[repo."github.com/acme".ai]');

  // Its repository follows it, and says so until it has its own.
  await pick(repo.name, `${repo.name} Repository`);
  await expect(runs).toContainText("Same as acme");
  await runWith("Claude Code");
  await expect(page.getByText("Goes over the choices of acme.")).toBeVisible();

  await pick("vercel/next.js", "vercel/next.js Repository");
  await runWith("Codex");
  await expect.poll(config).toContain('[repo."github.com/vercel/next.js".ai]');

  // A folder that isn't there is refused, and saved once it is.
  await pick("~/work", "~/work Folder");
  await runWith("Codex");
  await expect(page.getByRole("alert")).toContainText("There is no folder ~/work");
  expect(config()).not.toContain("~/work");
  mkdirSync(join(nit.home, "work"));
  await runWith("Codex");
  await expect.poll(config).toContain('[repo."~/work".ai]');

  await scope.click();
  await expect(page.getByRole("option")).toHaveText([
    "Everywhere",
    "acmeOrganization",
    `${repo.name}Repository`,
    "vercel/next.jsRepository",
    "~/workFolder",
  ]);
});
