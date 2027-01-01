import type { AccountEntry, KnownAgent, RepoAi } from "~/shared/server/nit";
import type { AiChoice, KeyProvider, Prefs } from "~/shared/server/wire";

/**
 * Something that can run AI: your own Claude Code or Codex login (`claude`), one of your accounts
 * (`account:work`), a key saved without a name (`key:anthropic`), an agent found on this machine
 * (`acp:opencode`), or the one you gave a command for (`acp`).
 */
export type Runner = {
  id: string;
  name: string;
  says?: string;
  /** Whose logo it has: a file of `web/assets/agents`, when there is one. */
  logo: string;
};

const AGENT_NAMES = { claude: "Claude Code", codex: "Codex" };
const PROVIDER_NAMES: Record<KeyProvider, string> = {
  anthropic: "Anthropic",
  openai: "OpenAI",
  compatible: "Model server",
};

/** A server's address without what every one has: `openrouter.ai`. */
const hostOf = (url: string) => (URL.canParse(url) ? new URL(url).host : url);

/** Servers whose address doesn't say the name their logo has. */
const SERVER_LOGOS: Record<string, string> = {
  "localhost:11434": "ollama",
  "127.0.0.1:11434": "ollama",
  "localhost:1234": "lmstudio",
  "127.0.0.1:1234": "lmstudio",
  "api.x.ai": "xai",
  "api.z.ai": "zai",
  "api.together.xyz": "togetherai",
  "api.fireworks.ai": "fireworks-ai",
  "integrate.api.nvidia.com": "nvidia",
};

/** Whose logo a server has: `openrouter` for `https://openrouter.ai/api/v1`. */
function serverLogo(url: string): string {
  const host = hostOf(url);
  return SERVER_LOGOS[host] ?? host.split(".").at(-2) ?? "";
}

/** What an account runs on: `Claude Code · API key`, `openrouter.ai · API key`. */
function accountSays({ agent, signIn, provider, url }: AccountEntry): string {
  if (agent === "nit") return `${provider === "compatible" ? hostOf(url) : PROVIDER_NAMES[provider]} · API key`;
  return signIn === "api-key" ? `${AGENT_NAMES[agent]} · API key` : AGENT_NAMES[agent];
}

const accountLogo = ({ agent, provider, url }: AccountEntry) =>
  agent !== "nit" ? agent : provider === "compatible" ? serverLogo(url) : provider;

export type Known = {
  accounts: AccountEntry[];
  /** The keys saved without a name, from before accounts had them. */
  keys: KeyProvider[];
  agents: KnownAgent[];
  prefs: Pick<Prefs, "nitUrl" | "acpCommand">;
};

/** Everything set up to run AI, in the order the list shows it. */
export function runnersOf({ accounts, keys, agents, prefs }: Known): Runner[] {
  return [
    { id: "claude", name: "Claude Code", logo: "claude" },
    { id: "codex", name: "Codex", logo: "codex" },
    ...accounts.map((a) => ({ id: `account:${a.name}`, name: a.name, says: accountSays(a), logo: accountLogo(a) })),
    ...keys.map((key) => ({
      id: `key:${key}`,
      name: PROVIDER_NAMES[key],
      logo: key === "compatible" ? serverLogo(prefs.nitUrl) : key,
      says: key === "compatible" ? `${hostOf(prefs.nitUrl)} · API key` : "API key",
    })),
    ...agents.map((a) => ({ id: `acp:${a.id}`, name: a.name, logo: a.id })),
    ...(prefs.acpCommand.trim() ? [{ id: "acp", name: prefs.acpCommand.trim(), says: "Command", logo: "" }] : []),
  ];
}

/** `id` as the list has it; one that is chosen but gone is still named. */
export function runnerNamed(runners: Runner[], id: string): Runner {
  const found = runners.find((r) => r.id === id);
  if (found) return found;
  const [kind, rest = ""] = id.split(/:(.*)/);
  const name = kind === "key" ? PROVIDER_NAMES[rest as KeyProvider] : rest;
  return {
    id,
    name: name || "Another agent",
    says: kind === "key" ? "No API key saved" : "Not set up here",
    logo: rest,
  };
}

const NONE: RepoAi = { reviewer: null, claude: null, codex: null, nit: null, acp: null, account: null };

/** The override that runs AI on `id`; with none, one that sets nothing. */
export function aiOf(id: string | null): RepoAi {
  if (!id) return NONE;
  const [kind, rest] = id.split(/:(.*)/);
  if (kind === "account" && rest) return { ...NONE, account: rest };
  if (kind === "key")
    return {
      ...NONE,
      reviewer: "nit",
      nit: { provider: rest as KeyProvider, model: null, url: null, effort: null },
    };
  if (kind === "acp")
    return {
      ...NONE,
      reviewer: "acp",
      acp: rest ? { agent: rest, command: null, model: null, effort: null } : null,
    };
  return { ...NONE, reviewer: kind === "codex" ? "codex" : "claude" };
}

/** What an override runs AI on; null when it leaves that to everywhere's. */
export function runnerOfAi(ai: RepoAi | null | undefined): string | null {
  if (ai?.account) return `account:${ai.account}`;
  if (!ai?.reviewer || ai.reviewer === "auto") return null;
  if (ai.reviewer === "nit") {
    const provider = ai.nit?.provider;
    return `key:${provider && provider !== "auto" ? provider : "anthropic"}`;
  }
  if (ai.reviewer === "acp") return ai.acp?.agent ? `acp:${ai.acp.agent}` : "acp";
  return ai.reviewer;
}

type Everywhere = Pick<Prefs, "aiAccount" | "reviewer" | "nitProvider" | "acpAgent">;

/** What runs AI everywhere. `chosen` is what the server takes while nothing is picked. */
export function runnerOfPrefs(p: Everywhere, chosen: AiChoice | undefined): string {
  if (p.aiAccount) return `account:${p.aiAccount}`;
  const way = p.reviewer === "auto" ? (chosen?.runs ?? "claude") : p.reviewer;
  if (way === "nit") return `key:${p.nitProvider === "auto" ? (chosen?.key ?? "anthropic") : p.nitProvider}`;
  if (way === "acp") return p.acpAgent ? `acp:${p.acpAgent}` : "acp";
  return way;
}

/** The preferences that run AI everywhere on `id`. */
export function prefsOf(id: string): Partial<Prefs> {
  const ai = aiOf(id);
  const change: Partial<Prefs> = { aiAccount: ai.account ?? "" };
  if (ai.account) return change;
  change.reviewer = ai.reviewer ?? "auto";
  if (ai.reviewer === "claude") change.auth = "login";
  if (ai.reviewer === "codex") change.codexAuth = "login";
  if (ai.nit?.provider) change.nitProvider = ai.nit.provider;
  // Another agent has other models: what was chosen for the last one doesn't carry over.
  if (ai.reviewer === "acp") Object.assign(change, { acpAgent: ai.acp?.agent ?? "", acpModel: "", acpEffort: "" });
  return change;
}
