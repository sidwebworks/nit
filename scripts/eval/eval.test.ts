import { expect, test } from "bun:test";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checked } from "./cases";
import { agentCommand, checkout, estimate, options, prompt } from "./review";
import { isFinding, scored, summarize, table } from "./score";
import { claudeUsage, codexUsage, findingsIn, type Usage } from "./stream";

const GIT_ENV = {
  ...process.env,
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_NAME: "Ann",
  GIT_AUTHOR_EMAIL: "ann@example.com",
  GIT_COMMITTER_NAME: "Ann",
  GIT_COMMITTER_EMAIL: "ann@example.com",
};

/** A repository with a base, the change, and a later fix: their commits. */
function repo() {
  const dir = mkdtempSync(join(tmpdir(), "nit-eval-repo-"));
  const git = (...args: string[]) => execFileSync("git", args, { cwd: dir, env: GIT_ENV, encoding: "utf8" }).trim();
  const commit = (text: string, message: string) => {
    writeFileSync(join(dir, "pay.ts"), text);
    git("add", "-A");
    git("commit", "-q", "-m", message);
    return git("rev-parse", "HEAD");
  };
  git("init", "-q", "-b", "main");
  const base = commit("export const pay = (cents: number) => cents;\n", "base");
  const head = commit("export const pay = (cents: number) => cents / 100;\n", "change");
  const fix = commit("export const pay = (cents: number) => cents;\n", "the fix");
  return { dir, base, head, fix };
}

const usage = (over: Partial<Usage> = {}): Usage => ({
  turns: 4,
  tools: { Read: 2, mcp__nit__execute: 1 },
  inputTokens: 1000,
  cachedTokens: 0,
  outputTokens: 200,
  costUsd: 0.5,
  final: "",
  failed: null,
  ...over,
});

const theCase = checked("pay", {
  repo: "/r",
  base: "a",
  head: "b",
  expected: [{ id: "units", path: "pay.ts", lines: [1], words: ["cents", "dollars"] }],
});

test("a case says what is wrong with it, field by field", () => {
  expect(checked("x", { repo: "/r", base: "a" })).toBe("x: head is a string it needs");
  expect(checked("x", { repo: "/r", base: "a", head: "b" })).toBe("x: expected is a list (empty for a clean change)");
  expect(checked("x", { repo: "/r", base: "a", head: "b", expected: [{ id: "e", path: "a.ts", lines: [0] }] })).toBe(
    "x: expected[0] needs id, path and lines ([line] or [first, last])",
  );
  expect(typeof theCase).toBe("object");
});

test("a finding is the expected one in its file, near its lines, saying one of its words", () => {
  if (typeof theCase === "string") throw new Error(theCase);
  const e = theCase.expected[0];
  if (!e) throw new Error("the case has no expected finding");
  const f = (line: number, body: string, path = "pay.ts") => ({ path, line, title: "", body });
  expect(isFinding(f(1, "Divides CENTS by 100"), e)).toBe(true);
  expect(isFinding(f(4, "dollars now"), e)).toBe(true);
  expect(isFinding(f(5, "dollars now"), e)).toBe(false);
  expect(isFinding(f(1, "a typo"), e)).toBe(false);
  expect(isFinding(f(1, "cents", "other.ts"), e)).toBe(false);
});

test("runs are summed by arm and compared with an earlier run", () => {
  if (typeof theCase === "string") throw new Error(theCase);
  const found = [{ path: "pay.ts", line: 1, title: "Returns dollars", body: "" }];
  const noise = [{ path: "pay.ts", line: 30, title: "Style", body: "" }];
  const runs = [
    scored(theCase, "nit", 60_000, usage(), found),
    scored(theCase, "code", 30_000, usage({ turns: 2 }), [...found, ...noise]),
    scored(theCase, "code", 1, usage({ failed: "error_max_turns" }), []),
  ];
  expect(runs[1]).toMatchObject({ found: ["units"], unmatched: 1 });
  const summary = summarize(runs, [theCase], ["nit", "code"]);
  expect(summary[1]).toMatchObject({ runs: 2, failed: 1, found: 1, expected: 2, turns: 2, executeCalls: 1 });
  const before = summarize([scored(theCase, "code", 40_000, usage({ turns: 5 }), [])], [theCase], ["code"]);
  const said = table(summary, before);
  expect(said.split("\n")[0]).toStartWith("arm   found");
  expect(said).toContain("1/2 (was 0/1)");
  expect(said).toContain("2 (-3)");
  expect(estimate(before, ["code"], 4)).toBe("About $2.00, at the earlier run's cost per run of each arm.");
  expect(estimate(before, ["nit", "code"], 4)).toStartWith("No earlier run says");
});

test("Claude Code's stream says the turns, the tools, the tokens, the cost and the last message", () => {
  const out = [
    JSON.stringify({ type: "system", subtype: "init" }),
    JSON.stringify({
      type: "assistant",
      message: { content: [{ type: "tool_use", name: "mcp__nit__diff" }, { type: "text" }] },
    }),
    JSON.stringify({ type: "assistant", message: { content: [{ type: "tool_use", name: "mcp__nit__diff" }] } }),
    JSON.stringify({
      type: "result",
      subtype: "success",
      num_turns: 3,
      total_cost_usd: 0.42,
      result: 'Done.\n```json\n[{"path": "pay.ts", "line": 1, "title": "Dollars"}]\n```',
      usage: { input_tokens: 10, cache_creation_input_tokens: 90, cache_read_input_tokens: 500, output_tokens: 70 },
    }),
  ].join("\n");
  const u = claudeUsage(out);
  expect(u).toMatchObject({ turns: 3, tools: { mcp__nit__diff: 2 }, inputTokens: 100, cachedTokens: 500, costUsd: 0.42 });
  expect(u.failed).toBeNull();
  expect(findingsIn(u.final)).toEqual([{ path: "pay.ts", line: 1, title: "Dollars", body: "" }]);
  expect(claudeUsage('{"type":"system"}').failed).toBe("no result: the run stopped early");
});

test("Codex's events say the same, without a cost", () => {
  const out = [
    JSON.stringify({ type: "item.completed", item: { type: "mcp_tool_call", server: "nit", tool: "execute" } }),
    JSON.stringify({ type: "item.completed", item: { type: "command_execution" } }),
    JSON.stringify({ type: "item.completed", item: { type: "agent_message", text: "[]" } }),
    JSON.stringify({ type: "turn.completed", usage: { input_tokens: 900, cached_input_tokens: 400, output_tokens: 50 } }),
  ].join("\n");
  expect(codexUsage(out)).toMatchObject({
    turns: 1,
    tools: { mcp__nit__execute: 1, shell: 1 },
    inputTokens: 500,
    cachedTokens: 400,
    costUsd: null,
    final: "[]",
  });
});

test("findings are the last JSON list in the message, and none when there is none", () => {
  expect(findingsIn('Two.\n[{"path": "./a.ts", "line": "3", "title": "t", "body": "b"}, {"title": "no place"}]')).toEqual([
    { path: "a.ts", line: 3, title: "t", body: "b" },
  ]);
  expect(findingsIn("No problems found.\n\n[]")).toEqual([]);
  expect(findingsIn("I couldn't finish.")).toEqual([]);
});

test("each arm's agent gets the same prompt and only its own tools", () => {
  if (typeof theCase === "string") throw new Error(theCase);
  const dir = mkdtempSync(join(tmpdir(), "nit-eval-cmd-"));
  const file = join(dir, "mcp.json");
  const builtin = agentCommand({ agent: "claude", model: null }, "/w", prompt(theCase), null, file);
  expect(JSON.parse(readFileSync(file, "utf8"))).toEqual({ mcpServers: {} });
  expect(builtin.args).toContain("--strict-mcp-config");
  expect(builtin.args[builtin.args.indexOf("--allowedTools") + 1]).not.toContain("mcp__nit");
  const withNit = agentCommand(
    { agent: "claude", model: "opus" },
    "/w",
    prompt(theCase),
    { binary: "/bin/nit", env: { NIT_PORT: "1" } },
    file,
  );
  expect(JSON.parse(readFileSync(file, "utf8")).mcpServers.nit).toEqual({
    command: "/bin/nit",
    args: ["mcp", "--repo", "/w"],
    env: { NIT_PORT: "1" },
  });
  expect(withNit.args.slice(-2)).toEqual(["--model", "opus"]);
  const codex = agentCommand({ agent: "codex", model: null }, "/w", "p", { binary: "/bin/nit", env: { A: "1" } }, file);
  expect(codex.args).toContain('mcp_servers={nit={command="/bin/nit", args=["mcp", "--repo", "/w"], env={A="1"}}}');
  expect(prompt(theCase)).toContain("from a (origin/main) to HEAD");
});

test("options default to every arm on Claude, as a dry run", () => {
  const o = options([], new Date("2026-12-28T10:00:00Z"));
  if (typeof o === "string") throw new Error(o);
  expect(o).toMatchObject({ arms: ["builtin", "nit", "code"], agent: "claude", repeat: 1, run: false });
  expect(o.out).toEndWith("2026-12-28T10-00-00-000Z");
  expect(options(["--arms", "nit,mine"])).toBe("no arm mine: the arms are builtin, nit, code");
  expect(options(["--repeat", "0"])).toBe("--repeat is a whole number from 1");
});

test("a run's checkout holds only the change: the later fix can't be read", () => {
  const r = repo();
  const dir = join(mkdtempSync(join(tmpdir(), "nit-eval-work-")), "w");
  checkout({ name: "pay", repo: r.dir, base: r.base, head: r.head, expected: [] }, dir);
  const git = (...args: string[]) => execFileSync("git", args, { cwd: dir, env: GIT_ENV, encoding: "utf8" }).trim();
  expect(git("rev-parse", "HEAD")).toBe(r.head);
  expect(git("rev-parse", "origin/main")).toBe(r.base);
  expect(git("log", "--all", "--format=%s").split("\n")).toEqual(["change", "base"]);
  expect(readFileSync(join(dir, "pay.ts"), "utf8")).toContain("cents / 100");
  // The repository itself is as it was.
  expect(execFileSync("git", ["rev-parse", "HEAD"], { cwd: r.dir, encoding: "utf8" }).trim()).toBe(r.fix);
});

test("a dry run checks the cases and says what it would run, calling no model", () => {
  const r = repo();
  const cases = mkdtempSync(join(tmpdir(), "nit-eval-cases-"));
  mkdirSync(cases, { recursive: true });
  const expected = [{ id: "units", path: "pay.ts", lines: [1], words: ["dollars"] }];
  writeFileSync(join(cases, "pay.json"), JSON.stringify({ repo: r.dir, base: r.base, head: r.head, expected }));
  writeFileSync(join(cases, "broken.json"), "{");
  const said = spawnSync("bun", [join(import.meta.dirname, "review.ts"), "--cases", cases, "--arms", "builtin,code"], {
    encoding: "utf8",
  });
  expect(said.status).toBe(0);
  expect(said.stderr).toContain("broken.json: not JSON");
  expect(said.stdout).toContain("1 case(s) × 2 arm(s) × 1: 2 runs of claude.");
  expect(said.stdout).toContain("pay: 1 file changed, 1 insertion(+), 1 deletion(-), 1 expected finding(s)");
  expect(said.stdout).toContain("A dry run: nothing was run.");
});
