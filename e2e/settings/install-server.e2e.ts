import { chmodSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("a language server that isn't installed installs from its menu, or says why it didn't", async ({
  shop,
  nit,
  app,
  screen,
}) => {
  const program = (name: string, script: string) => {
    writeFileSync(join(nit.binDir, name), `#!/bin/sh\n${script}\n`);
    chmodSync(join(nit.binDir, name), 0o755);
  };
  await shop.open({ "a.zig": "const a = 1;\n" }, { "a.zig": "const a = 2;\n" });
  try {
    program("brew", 'echo "Error: No internet" >&2\nexit 1');
    await app.open(`${nit.url}/settings?page=languages`);
    const menu = screen.getByRole("button", { name: "Install the Zig server" });
    await menu.click();
    await expect(screen.getByRole("menu")).toContainText("brew install zls");
    await screen.getByRole("menuitem", { name: "Copy command" }).click();
    await expect(screen.getByRole("menu")).toBeHidden();

    await menu.click();
    await screen.getByRole("menuitem", { name: "Install" }).click();
    const why = screen.getByRole("alert").filter({ hasText: "It didn't install: Error: No internet" });
    await expect(why).toBeVisible();

    // Homebrew's part: the arguments it was given, and the program it leaves on PATH.
    const zls = join(nit.binDir, "zls");
    program(
      "brew",
      `[ "$*" = "install zls" ] || exit 1\nprintf '#!/bin/sh\\necho 0.15.0\\n' > '${zls}'\nchmod 755 '${zls}'`,
    );
    await menu.click();
    await screen.getByRole("menuitem", { name: "Install" }).click();
    await expect(screen.getByRole("switch", { name: /^Zig server for this repository/ })).toBeVisible();
    await expect(why).toBeHidden();
    await expect(menu).toBeHidden();
  } finally {
    // The nit is shared by the worker's tests.
    for (const name of ["brew", "zls"]) rmSync(join(nit.binDir, name), { force: true });
  }
});
