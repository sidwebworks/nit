import { expect, test } from "bun:test";
import { Effect } from "effect";
import { Refused, Unsure } from "~/shared/server/answers";
import type { Language, YourServer } from "~/shared/server/nit";
import {
  choicesOf,
  entryOf,
  formOf,
  type LanguageServersApi,
  LanguageServersService,
  linterChoicesOf,
  NO_ANSWER,
  newForm,
  wordsOf,
} from "./language-servers-service";

const typescript = (over: Partial<Language> = {}): Language => ({
  id: "typescript",
  name: "TypeScript, JavaScript",
  kind: "nit",
  files: { ts: "typescript", tsx: "typescriptreact", js: "javascript" },
  reads: { definitions: true, syntaxDiff: true },
  inUse: true,
  starts: { everywhere: false, here: null, held: null },
  nitsChoice: "The project's TypeScript 7 tsc, else typescript-language-server, else tsrs.",
  chosen: null,
  servers: [
    { id: "tsc", name: "TypeScript 7", found: false, install: "Add @typescript/native-preview." },
    { id: "tsrs", name: "tsrs", found: true, install: "npm i -g tsgo" },
  ],
  answering: null,
  problem: null,
  linters: [],
  ...over,
});

const yours = (id: string, extensions: Record<string, string>, over: Partial<YourServer> = {}): YourServer => ({
  id,
  name: id,
  command: [id, "--stdio"],
  extensions,
  initializationOptions: "",
  problem: null,
  ...over,
});

test("a language can have nit's choice, a server nit knows, or one of yours that reads its files", () => {
  const mine = [yours("tsgo", { ts: "typescript" }), yours("nixd", { nix: "nix" }), yours("oxc", { js: "javascript" })];
  const choices = choicesOf(typescript({ linters: [{ id: "oxc", server: null, problem: null }] }), mine);
  expect(choices.map((c) => c.id)).toEqual([null, "tsc", "tsrs", "tsgo"]);
  expect(choices[0]?.about).toContain("tsc");
  expect(choices[1]?.about).toBe("Not installed. Add @typescript/native-preview.");
  expect(choices[3]).toMatchObject({ about: "tsgo --stdio", yours: { id: "tsgo" } });
});

test("a linter is one of yours that reads its files and isn't its server or a linter already", () => {
  const mine = [yours("tsgo", { ts: "typescript" }), yours("oxc", { js: "javascript" }), yours("biome", { tsx: "x" })];
  const language = typescript({ chosen: "tsgo", linters: [{ id: "biome", server: null, problem: null }] });
  expect(linterChoicesOf(language, mine).map((s) => s.id)).toEqual(["oxc"]);
});

test("a command is split as a shell would, quotes keeping words together", () => {
  expect(wordsOf("  oxc_language_server --stdio ")).toEqual(["oxc_language_server", "--stdio"]);
  expect(wordsOf(`node "/my tools/server.js" '' --a='b c'`)).toEqual(["node", "/my tools/server.js", "", "--a=b c"]);
  expect(wordsOf("")).toEqual([]);
});

test("the form starts with the language's file types and sends what nit reads", () => {
  const form = newForm(typescript());
  expect(form.files).toContainEqual({ ext: "tsx", languageId: "typescriptreact" });
  const entry = entryOf({
    name: " tsgo ",
    command: "tsgo --lsp",
    files: [
      { ext: ".ts", languageId: "typescript" },
      { ext: " ", languageId: "" },
    ],
    options: ' {"a": 1} ',
  });
  expect(entry).toEqual({
    id: "tsgo",
    command: ["tsgo", "--lsp"],
    extensions: { ts: "typescript" },
    initializationOptions: '{"a": 1}',
  });
  // One of yours comes back as you wrote it.
  const back = formOf(yours("my tool", { nix: "nix" }, { command: ["/opt/my tool/bin", "-v"] }));
  expect(entryOf(back)).toEqual({
    id: "my tool",
    command: ["/opt/my tool/bin", "-v"],
    extensions: { nix: "nix" },
    initializationOptions: "",
  });
});

const saved = Effect.succeed({ saved: true });

test("a change asks the page again, and a refusal says nit's reason", async () => {
  let refreshed = 0;
  const asked: unknown[] = [];
  const server: LanguageServersApi = {
    chooseServer: (language, server) => {
      asked.push([language, server]);
      return server === "gone" ? Effect.fail(new Refused('There\'s no server "gone"', "POST x", 400)) : saved;
    },
    saveServer: () => saved,
    removeServer: () => Effect.fail(new Unsure({ asked: "POST x", cause: new Error("down") })),
    lintWith: () => saved,
    startEverywhere: (language, on) => {
      asked.push([language, on]);
      return saved;
    },
  };
  const service = new LanguageServersService(server, async () => refreshed++);
  await service.choose("typescript", "tsrs", null);
  expect(refreshed).toBe(1);
  await service.startEverywhere("go", true, null);
  expect(refreshed).toBe(2);
  await expect(service.choose("typescript", "gone", "r1")).rejects.toThrow('There\'s no server "gone"');
  expect(refreshed).toBe(3);
  await expect(service.remove("tsgo", null)).rejects.toThrow(NO_ANSWER);
  expect(asked).toEqual([
    ["typescript", "tsrs"],
    ["go", true],
    ["typescript", "gone"],
  ]);
});
