import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "../test.ts";

const NOTES = `return nit.plugin({
	name = "notes",
	version = "1.2.0",
	description = "Notes beside the code",
	commands = {
		{ id = "notes.add", title = "Add a note", keys = "g n", run = function() end },
	},
})
`;

test("Plugins lists yours with a switch each, a card opens its drawer that a click beside closes, and one that can't be read is read again once fixed", async ({
  nit,
  shop,
  page,
}) => {
  const folder = (name: string) => join(nit.configDir, "plugins", name);
  const write = (name: string, lua: string) => {
    mkdirSync(folder(name), { recursive: true });
    writeFileSync(join(folder(name), "plugin.lua"), lua);
  };
  write("notes", NOTES);
  write("ledger", "return nit.plugin({\n");
  try {
    await shop.open({ "a.ts": "a\n" }, { "a.ts": "b\n" });
    await page.goto(`${nit.url}/settings?page=plugins`);
    const main = page.getByRole("main").last();
    await expect(main.getByText("Notes beside the code")).toBeVisible();
    await expect(main.getByText("Can't be read, line 2")).toBeVisible();
    // Those bundled with nit are listed after yours, marked core.
    const githubCard = main.locator("[data-row]").filter({ has: main.getByRole("button", { name: "GitHub details" }) });
    await expect(githubCard).toContainText("core");
    await expect(githubCard).toContainText("Forge");

    // Off with its switch: config.toml says so, and the row does.
    await main.getByRole("switch", { name: "Notes plugin" }).click();
    await expect(main.getByText("Off", { exact: true })).toBeVisible();
    expect(readFileSync(join(nit.configDir, "config.toml"), "utf8")).toMatch(/\[plugins\.notes\]\s+on = false/);

    await main.getByRole("button", { name: "Notes details" }).click();
    const notes = page.getByRole("dialog", { name: "Notes" });
    await expect(notes.getByRole("note")).toHaveText(/You turned it off/);
    await expect(notes.getByText("Add a note")).toBeVisible();
    await expect(notes.getByRole("img", { name: "Anywhere" })).toBeVisible();
    await expect(notes.locator("kbd")).not.toHaveCount(0);
    await expect(page).toHaveURL(/page=plugins%2Fnotes|page=plugins\/notes/);
    await notes.getByRole("button", { name: "Turn on" }).click();
    await expect(notes.getByRole("note")).toHaveCount(0);
    expect(readFileSync(join(nit.configDir, "config.toml"), "utf8")).toMatch(/\[plugins\.notes\]\s+on = true/);
    // A click beside it closes it, though it is over Settings.
    await page.mouse.click(40, 400);
    await expect(notes).toBeHidden();

    await main.getByRole("button", { name: "Ledger details" }).click();
    const ledger = page.getByRole("dialog", { name: "Ledger" });
    await expect(ledger.getByRole("alert")).toContainText("plugin.lua:2");
    await expect(ledger.getByRole("button", { name: "Open plugin.lua" })).toBeVisible();
    write("ledger", NOTES.replaceAll("notes", "ledger").replace("Notes beside the code", "What was paid"));
    await ledger.getByRole("button", { name: "Check again" }).click();
    await expect(ledger.getByText("Add a note")).toBeVisible();
    await expect(ledger.getByRole("button", { name: "Check again" })).toHaveCount(0);
  } finally {
    rmSync(folder("notes"), { recursive: true, force: true });
    rmSync(folder("ledger"), { recursive: true, force: true });
  }
});
