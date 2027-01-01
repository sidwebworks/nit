import { expect, test } from "bun:test";
import type { AccountEntry } from "~/shared/server/nit";
import { DEFAULT_PREFS } from "~/shared/server/wire";
import { aiOf, prefsOf, runnerNamed, runnerOfAi, runnerOfPrefs, runnersOf } from "./runners";

const account = (entry: Partial<AccountEntry>): AccountEntry => ({
  name: "work",
  agent: "claude",
  provider: "anthropic",
  url: "",
  model: "",
  folder: "",
  signIn: "account",
  signedInAs: null,
  ...entry,
});

test("everything set up is listed once, with what it runs on", () => {
  const runners = runnersOf({
    accounts: [
      account({}),
      account({ name: "router", agent: "nit", provider: "compatible", url: "https://openrouter.ai/api/v1" }),
    ],
    keys: ["openai"],
    agents: [{ id: "opencode", name: "OpenCode", command: "opencode acp" }],
    prefs: { nitUrl: "", acpCommand: "my-agent --acp" },
  });
  expect(runners.map((r) => `${r.id} | ${r.name} | ${r.says ?? ""} | ${r.logo}`)).toEqual([
    "claude | Claude Code |  | claude",
    "codex | Codex |  | codex",
    "account:work | work | Claude Code | claude",
    "account:router | router | openrouter.ai · API key | openrouter",
    "key:openai | OpenAI | API key | openai",
    "acp:opencode | OpenCode |  | opencode",
    "acp | my-agent --acp | Command | ",
  ]);
  expect(runnerNamed(runners, "account:gone").name).toBe("gone");
});

test("a runner saved for a scope, a review or everywhere is read back as itself", () => {
  for (const id of ["claude", "codex", "account:work", "key:openai", "key:compatible", "acp:opencode", "acp"]) {
    expect(runnerOfAi(aiOf(id))).toBe(id);
    expect(runnerOfPrefs({ ...DEFAULT_PREFS, ...prefsOf(id) }, undefined)).toBe(id);
  }
  expect(runnerOfAi(aiOf(null))).toBeNull();
});

test("picking a login takes the account out, and with nothing picked it is what the server takes", () => {
  const onAccount = { ...DEFAULT_PREFS, aiAccount: "work" };
  expect(runnerOfPrefs({ ...onAccount, ...prefsOf("codex") }, undefined)).toBe("codex");
  expect(runnerOfPrefs(DEFAULT_PREFS, { runs: "nit", key: "openai" })).toBe("key:openai");
  expect(runnerOfPrefs(DEFAULT_PREFS, { runs: "claude", key: null })).toBe("claude");
});
