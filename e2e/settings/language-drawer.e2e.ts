import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

test("a language's drawer adds a server of yours, chooses it, goes back to nit's choice and removes it", async ({
  shop,
  nit,
  page,
}) => {
  const config = join(nit.configDir, "config.toml");
  const before = readFileSync(config, "utf8");
  const written = () => readFileSync(config, "utf8");
  await shop.open({ "a.ts": "const a = 1;\n" }, { "a.ts": "const a = 2;\n" });
  try {
    await page.goto(`${nit.url}/settings?page=languages`);
    await page.getByRole("button", { name: "TypeScript, JavaScript settings" }).click();
    const drawer = page.getByRole("dialog", { name: "TypeScript, JavaScript" });
    await expect(drawer).toBeVisible();
    await expect(page.getByRole("radio", { name: "nit's choice" })).toBeChecked();

    await page.getByRole("button", { name: "Add your own…" }).click();
    const form = page.getByRole("form", { name: "Add your own server" });
    // A name nit has for its own: said before it is saved, and Save waits.
    await form.getByLabel("Name").fill("tsrs");
    await form.getByLabel("Command").fill("tsgo --lsp");
    await expect(form.getByRole("alert")).toContainText('nit has its own "tsrs"');
    await expect(form.getByLabel("Language id for .tsx")).toHaveValue("typescriptreact");
    await form.getByLabel("Name").fill("tsgo");
    await expect(form.getByRole("alert")).toBeEmpty();
    await form.getByRole("button", { name: "Save" }).click();

    // Saved and chosen: it answers for TypeScript from now on, once it is on here.
    const tsgo = page.getByRole("radio", { name: "tsgo" });
    await expect(tsgo).toBeChecked();
    await expect.poll(written).toContain('[language-servers.tsgo]\ncommand = ["tsgo", "--lsp"]');
    await expect.poll(written).toContain('[languages.typescript]\nserver = "tsgo"');

    await page.getByRole("button", { name: "Back to nit's choice" }).click();
    await expect(page.getByRole("radio", { name: "nit's choice" })).toBeChecked();
    await expect.poll(written).not.toContain("[languages.typescript]");
    // The radio is drawn by its label: a click there chooses it.
    await page.locator("label").filter({ has: tsgo }).click();
    await expect(tsgo).toBeChecked();
    await expect.poll(written).toContain('server = "tsgo"');

    // Removed, it goes from every place that named it: nit's choice answers again.
    const remove = page.getByRole("button", { name: "Remove", exact: true });
    await remove.click();
    await page.getByRole("button", { name: "Remove tsgo?" }).click();
    await expect(tsgo).toBeHidden();
    await expect(page.getByRole("radio", { name: "nit's choice" })).toBeChecked();
    await expect.poll(written).not.toContain("tsgo");

    // Closed, the list is where it was beneath it.
    await drawer.getByRole("button", { name: "Close" }).click();
    await expect(drawer).toBeHidden();
    await expect(page.getByRole("heading", { level: 2, name: "Languages" })).toBeVisible();
  } finally {
    // The nit is shared by the worker's tests.
    writeFileSync(config, before);
  }
});

test("a server for a language nit has none for is added from the foot of the page, and is a language of its own", async ({
  shop,
  nit,
  page,
}) => {
  const config = join(nit.configDir, "config.toml");
  const before = readFileSync(config, "utf8");
  const written = () => readFileSync(config, "utf8");
  await shop.open({ "a.ts": "const a = 1;\n" }, { "a.ts": "const a = 2;\n" });
  try {
    await page.goto(`${nit.url}/settings?page=languages`);
    await page.getByRole("button", { name: "Add a server for a language not listed" }).click();
    const drawer = page.getByRole("dialog", { name: "Add a server" });
    const form = drawer.getByRole("form", { name: "Add your own server" });
    await form.getByLabel("Name").fill("nil");
    await form.getByLabel("Command").fill("nil");
    await form.getByLabel("Extension 1", { exact: true }).fill("nix");
    await form.getByLabel("Language id for .nix").fill("nix");
    await form.getByRole("button", { name: "Save" }).click();

    await expect(drawer).toBeHidden();
    await expect.poll(written).toContain('[language-servers.nil]\ncommand = ["nil"]');
    await expect(page.getByRole("button", { name: "nil settings" })).toBeVisible();
  } finally {
    // The nit is shared by the worker's tests.
    writeFileSync(config, before);
  }
});

test("a language with no server says what nit reads of it, and a server added there is a language of its own", async ({
  shop,
  nit,
  page,
}) => {
  const config = join(nit.configDir, "config.toml");
  const before = readFileSync(config, "utf8");
  const written = () => readFileSync(config, "utf8");
  await shop.open({ "a.ts": "const a = 1;\n" }, { "a.ts": "const a = 2;\n" });
  try {
    await page.goto(`${nit.url}/settings?page=languages`);
    await page.getByRole("button", { name: "Kotlin settings" }).click();
    const drawer = page.getByRole("dialog", { name: "Kotlin" });
    await expect(drawer.getByText("Syntax diff", { exact: true })).toBeVisible();
    await drawer.getByRole("button", { name: "Add a server" }).click();
    const form = drawer.getByRole("form", { name: "Add your own server" });
    // Its files come filled in, each with the language id a server is told.
    await expect(form.getByLabel("Language id for .kt", { exact: true })).toHaveValue("kotlin");
    await form.getByLabel("Name").fill("kls");
    await form.getByLabel("Command").fill("kotlin-language-server");
    await form.getByRole("button", { name: "Save" }).click();

    await expect.poll(written).toContain('[language-servers.kls]\ncommand = ["kotlin-language-server"]');
    await expect(page.getByRole("dialog", { name: "kls" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Kotlin settings" })).toHaveCount(0);
  } finally {
    // The nit is shared by the worker's tests.
    writeFileSync(config, before);
  }
});

test("a language's server starts in every repository, and one repository turns it off or goes back to that", async ({
  shop,
  nit,
  page,
}) => {
  const config = join(nit.configDir, "config.toml");
  const before = readFileSync(config, "utf8");
  const written = () => readFileSync(config, "utf8");
  await shop.open({ "a.go": "package a\n" }, { "a.go": "package a\n\nvar A = 1\n" });
  try {
    await page.goto(`${nit.url}/settings?page=languages`);
    await page.getByRole("button", { name: "Go settings" }).click();
    const drawer = page.getByRole("dialog", { name: "Go" });
    const everywhere = drawer.getByRole("switch", { name: "Go server in every repository" });
    await everywhere.click();
    await expect(everywhere).toBeChecked();
    await expect.poll(written).toContain("[languages.go]\non = true");

    // The repository follows it, until its own switch says otherwise; reset, it follows again.
    const here = drawer.getByRole("switch", { name: "Go server in this repository" });
    const reset = drawer.getByRole("button", { name: "Reset to default" });
    await expect(here).toBeChecked();
    await expect(reset).toBeHidden();
    await here.click();
    await expect(here).not.toBeChecked();
    await expect.poll(written).toContain('language-servers-off = ["go"]');
    await reset.click();
    await expect(here).toBeChecked();
    await expect(reset).toBeHidden();
    await expect.poll(written).not.toContain("language-servers-off");

    await everywhere.click();
    await expect(everywhere).not.toBeChecked();
    await expect.poll(written).not.toContain("[languages.go]");
  } finally {
    // The nit is shared by the worker's tests.
    writeFileSync(config, before);
  }
});

test("a server that runs the branch's code has only the repository's switch, and one for every repository only to turn off", async ({
  shop,
  nit,
  page,
}) => {
  const config = join(nit.configDir, "config.toml");
  const before = readFileSync(config, "utf8");
  const written = () => readFileSync(config, "utf8");
  await shop.open({ "b.cs": "class B {}\n" }, { "b.cs": "class B { int x; }\n" });
  const drawer = page.getByRole("dialog", { name: "C#" });
  const everywhere = drawer.getByRole("switch", { name: "C# server in every repository" });
  const here = drawer.getByRole("switch", { name: "C# server in this repository" });
  const open = async () => {
    await page.goto(`${nit.url}/settings?page=languages`);
    await page.getByRole("button", { name: "C# settings" }).click();
  };
  try {
    await open();
    await expect(here).not.toBeChecked();
    await expect(everywhere).toHaveCount(0);
    await expect(drawer.getByText("which can run this branch's build targets")).toBeVisible();
    await here.click();
    await expect(here).toBeChecked();
    await expect.poll(written).toContain('language-servers = ["csharp"]');

    // On everywhere in config.toml, it still waits here, and the switch is there to turn that off.
    writeFileSync(config, `${before}\n[languages.csharp]\non = true\n`);
    await open();
    await expect(everywhere).toBeChecked();
    await expect(here).not.toBeChecked();
    await everywhere.click();
    await expect(everywhere).toHaveCount(0);
    await expect.poll(written).not.toContain("[languages.csharp]");
  } finally {
    // The nit is shared by the worker's tests.
    writeFileSync(config, before);
  }
});
