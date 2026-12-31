import { chmodSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, forThisRepository, test } from "../test.ts";

test("a language server that isn't installed shows its command, installs and is turned on, or says why it didn't", async ({
  shop,
  nit,
  page,
}) => {
  const program = (name: string, script: string) => {
    writeFileSync(join(nit.binDir, name), `#!/bin/sh\n${script}\n`);
    chmodSync(join(nit.binDir, name), 0o755);
  };
  // Go's: its command is the same on every system.
  await shop.open({ "a.go": "package a\n" }, { "a.go": "package a\n\nvar A = 1\n" });
  const command = "go install golang.org/x/tools/gopls@latest";
  try {
    program("go", 'echo "go: no internet" >&2\nexit 1');
    await page.goto(`${nit.url}/settings?page=languages`);
    await forThisRepository(page);
    const install = page.getByRole("button", { name: "Install the Go server" });
    await install.click();
    await expect(page.getByText(command)).toBeVisible();
    await page.getByRole("button", { name: "Cancel" }).click();
    await expect(page.getByText(command)).toBeHidden();

    await install.click();
    await page.getByRole("button", { name: "Run it" }).click();
    // In its popover, which stays open: no toast says it again.
    await expect(page.getByRole("alert").filter({ hasText: "no internet" })).toBeVisible();
    await expect(page.locator(".toast")).toHaveCount(0);

    // Go's part: the arguments it was given, and the program it leaves on PATH.
    const gopls = join(nit.binDir, "gopls");
    program(
      "go",
      `[ "$*" = "install golang.org/x/tools/gopls@latest" ] || exit 1\nprintf '#!/bin/sh\\necho v0.20.0\\n' > '${gopls}'\nchmod 755 '${gopls}'`,
    );
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("switch", { name: /^Go server for this repository/ })).toBeChecked();
    await expect(page.getByText("no internet")).toBeHidden();
    await expect(install).toBeHidden();
  } finally {
    // The nit is shared by the worker's tests.
    for (const name of ["go", "gopls"]) rmSync(join(nit.binDir, name), { force: true });
  }
});
