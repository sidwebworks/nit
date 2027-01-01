import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("Bindings says where the repository's file is, and what is wrong in it with the line and the fix", async ({
  nit,
  shop,
  page,
}) => {
  const repo = await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
  const row = page.locator("[data-row]").filter({ hasText: "Repository file" });
  const open = () => page.goto(`${nit.url}/settings?page=bindings`);
  await open();
  await expect(row).toContainText("None");

  const file = join(repo.dir, "nit.toml");
  writeFileSync(file, '[commands]\neditor = "zed"\n');
  await open();
  await expect(row).toContainText("nit.toml");
  await expect(row).toContainText("Only on this machine");

  writeFileSync(file, '[files]\ntest = []\n\n[ai]\nreviewer = "codex"\n');
  writeFileSync(join(repo.dir, ".nit.toml"), "");
  await open();
  await expect(row).toContainText("nit no longer reads");
  await expect(row.getByRole("listitem").filter({ hasText: "files.test" })).toContainText(":2");
  await expect(row.getByRole("listitem").filter({ hasText: "ai" }).last()).toContainText(":4");

  writeFileSync(file, '[commands]\neditor = "zed"\n');
  rmSync(join(repo.dir, ".nit.toml"));
  repo.git("add", "nit.toml");
  repo.git("commit", "-qm", "config");
  await open();
  await expect(row).toContainText("Committed");
  await expect(row).toContainText("git rm --cached nit.toml");
});
