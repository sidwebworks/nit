import { chmodSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, fileRow, forThisRepository, newLine, test } from "../test.ts";

// A stand-in server for .nix files, which nit has no grammar for: it knows `greet`, and nothing else.
const SERVER = `
let read = Buffer.alloc(0);
let root = "";
const send = (message) => {
  const body = JSON.stringify({ jsonrpc: "2.0", ...message });
  process.stdout.write("Content-Length: " + Buffer.byteLength(body) + "\\r\\n\\r\\n" + body);
};
const files = {};
const at = (file, line, character) => ({
  uri: root + "/" + file,
  range: { start: { line, character }, end: { line, character: character + 5 } },
});
const answer = ({ method, params }) => {
  if (method === "initialize") {
    root = params.workspaceFolders[0].uri.replace(/\\/$/, "");
    return { capabilities: { textDocumentSync: 1, definitionProvider: true, referencesProvider: true } };
  }
  if (!method.startsWith("textDocument/")) return null;
  const line = files[params.textDocument.uri].split("\\n")[params.position.line];
  if (!/^greet/.test(line.slice(params.position.character))) return null;
  const declared = at("lib.nix", 0, 0);
  return method === "textDocument/definition" ? declared : [declared, at("main.nix", 1, 8)];
};
process.stdin.on("data", (chunk) => {
  read = Buffer.concat([read, chunk]);
  for (;;) {
    const head = read.indexOf("\\r\\n\\r\\n");
    if (head < 0) return;
    const size = Number(/Content-Length: (\\d+)/i.exec(read.subarray(0, head).toString())[1]);
    if (read.length < head + 4 + size) return;
    const message = JSON.parse(read.subarray(head + 4, head + 4 + size).toString());
    read = read.subarray(head + 4 + size);
    if (message.method === "textDocument/didOpen") files[message.params.textDocument.uri] = message.params.textDocument.text;
    if (message.id !== undefined && message.method) send({ id: message.id, result: answer(message) });
  }
});
`;

// tools.ts declares both names too: no answer for a .nix file.
const base = {
  "lib.nix": "greet = name: name;\n",
  "tools.ts": "export const greet = 1;\nexport const plain = 2;\n",
  "main.nix": "let\n  msg = greet 1;\n  other = plain;\n",
};
const feat = { ...base, "main.nix": "let\n  msg = greet 2;\n  other = plain + 1;\n" };

test("a server added in config.toml answers for a language nit doesn't read, and nothing else does", async ({
  shop,
  nit,
  page,
}) => {
  const config = join(nit.configDir, "config.toml");
  const before = readFileSync(config, "utf8");
  const program = join(nit.binDir, "nix-server");
  writeFileSync(`${program}.cjs`, SERVER);
  writeFileSync(program, `#!/bin/sh\nexec '${process.execPath}' '${program}.cjs'\n`);
  chmodSync(program, 0o755);
  writeFileSync(
    config,
    `${before}\n[language-servers.nix]\nname = "Nix"\ncommand = ["nix-server"]\nextensions = { nix = "nix" }\n`,
  );
  try {
    const repo = await shop.open(base, feat);
    await page.goto(`${nit.url}/settings?page=languages`);
    await forThisRepository(page);
    const on = page.getByRole("switch", { name: /^Nix server for this repository/ });
    await on.click();
    await expect(on).toBeChecked();

    await shop.review(repo);
    await fileRow(page, "main.nix").click();
    const ask = async (line: number, name: string, what: RegExp) => {
      await newLine(page, line).getByText(name).click({ button: "right" });
      await page.getByRole("menuitem", { name: what }).click();
    };
    await ask(3, "plain", /^Go to definition of plain/);
    await expect(page.getByText(/^No definition of plain/)).toBeVisible();
    await ask(3, "plain", /^Find references/);
    const found = page.getByRole("region", { name: "References" });
    await expect(found.getByRole("button", { name: /^Show 1 text match/ })).toBeVisible();
    await expect(found).not.toContainText("tools.ts");

    await ask(2, "greet", /^Find references/);
    await expect(found).toContainText("lib.nix");
    await expect(found).not.toContainText("tools.ts");

    await ask(2, "greet", /^Go to definition of greet/);
    await expect(page.getByRole("navigation", { name: "File path" })).toContainText("lib.nix");
  } finally {
    // The nit is shared by the worker's tests.
    writeFileSync(config, before);
    for (const file of [program, `${program}.cjs`]) rmSync(file, { force: true });
  }
});
