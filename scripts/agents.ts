// The agents nit knows by name: crates/nit-agents/src/agents.json, taken from the public
// ACP registry (https://agentclientprotocol.com/registry). nit only looks for an agent's program
// on your PATH; it installs nothing. Run by hand before a release, then read the diff:
//   bun scripts/agents.ts
// It asks the registry for its agents, and npm for the program name of each npm package.
import { writeFileSync } from "node:fs";
import { basename, join } from "node:path";

const REGISTRY = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const OUT = join(import.meta.dir, "../crates/nit-agents/src/agents.json");

// Left out: the adapters for the two agents nit drives itself, and Gemini CLI, whose sign-in
// Google now turns away for individuals in favour of Antigravity, which is listed. A Gemini CLI
// that still signs in can be the reviewer by its command, `gemini --acp`.
const SKIP = new Set(["claude-acp", "codex-acp", "gemini"]);
// Where the name in the registry's archive is not the name the program is installed under.
const PROGRAM: Record<string, string> = { poolside: "pool" };
// Where the registry lists a server file for editors to download, and the agent's own
// command-line program speaks ACP itself: Antigravity's `agy acp`.
const COMMAND: Record<string, { program: string; args: string[] }> = {
  "antigravity-acp": { program: "agy", args: ["acp"] },
};

type Run = { cmd?: string; package?: string; args?: string[] };
type Entry = {
  id: string;
  name: string;
  distribution: { binary?: Record<string, Run>; npx?: Run; uvx?: Run };
};

/** The program an npm package installs: the first name in its `bin`. */
async function npmProgram(spec: string): Promise<string | null> {
  const at = spec.lastIndexOf("@");
  const [name, version] = at > 0 ? [spec.slice(0, at), spec.slice(at + 1)] : [spec, "latest"];
  const res = await fetch(`https://registry.npmjs.org/${name}/${version}`);
  if (!res.ok) return null;
  const { bin } = (await res.json()) as { bin?: string | Record<string, string> };
  if (typeof bin === "string") return basename(name);
  return bin ? (Object.keys(bin)[0] ?? null) : null;
}

/** An agent's program and arguments, or null when the registry doesn't say what to run. */
async function command(e: Entry): Promise<{ program: string; args: string[] } | null> {
  const fixed = COMMAND[e.id];
  if (fixed) return fixed;
  const { binary, npx } = e.distribution;
  const run = binary?.["darwin-aarch64"] ?? Object.values(binary ?? {})[0];
  if (run?.cmd) {
    // "./bin/pool-darwin-arm64" is "pool" once installed.
    const program = basename(run.cmd).replace(/-(darwin|macos|linux|windows)\b.*$/, "");
    return { program: PROGRAM[e.id] ?? program, args: run.args ?? [] };
  }
  if (npx?.package) {
    const program = PROGRAM[e.id] ?? (await npmProgram(npx.package));
    return program ? { program, args: npx.args ?? [] } : null;
  }
  return null;
}

const { agents } = (await (await fetch(REGISTRY)).json()) as { agents: Entry[] };
const known: { id: string; name: string; program: string; args: string[] }[] = [];
const seen = new Set<string>();
for (const e of agents) {
  if (SKIP.has(e.id)) continue;
  const run = await command(e);
  if (!run) {
    console.error(`skipped ${e.id}: no program to look for`);
    continue;
  }
  // Two entries for one program (OpenCode and its next version) are one agent on your PATH.
  const key = [run.program, ...run.args].join(" ");
  if (seen.has(key)) continue;
  seen.add(key);
  known.push({ id: e.id, name: e.name, ...run });
}
known.sort((a, b) => a.name.localeCompare(b.name, "en", { sensitivity: "base" }));
writeFileSync(OUT, `${JSON.stringify(known, null, 2)}\n`);
console.log(`${known.length} agents in ${OUT}`);
