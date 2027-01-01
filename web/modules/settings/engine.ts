import type { AuthStatus } from "~/shared/server/wire";

export type Auth = AuthStatus | null;

/** A reviewer's sign-in as an indicator: signed in how, or what's missing. */
export function authStatus(name: string, a: Auth, usingKey: boolean) {
  if (!a) return { tone: "bg-ink-3", text: "Checking…", ok: true };
  if (!a.installed) return { tone: "bg-orange", text: `${name} isn't installed`, ok: false };
  if (usingKey)
    return a.hasKey
      ? { tone: "bg-green", text: "Using your API key", ok: true }
      : { tone: "bg-orange", text: "No API key saved", ok: false };
  return a.loggedIn
    ? {
        tone: "bg-green",
        text: a.method ? (a.method === "claude.ai" ? "Claude subscription" : a.method) : "Signed in",
        ok: true,
      }
    : { tone: "bg-orange", text: "Not signed in", ok: false };
}

/**
 * Whose API key this is, by the prefix the provider gives its keys: Anthropic's start `sk-ant-`,
 * OpenAI's project and service keys `sk-proj-` and `sk-svcacct-`. Anything else (an old OpenAI
 * key, OpenRouter's `sk-or-`) can't be told apart, and is nobody's here.
 */
export function keyOwner(key: string): "anthropic" | "openai" | null {
  const k = key.trim();
  if (k.startsWith("sk-ant-")) return "anthropic";
  if (k.startsWith("sk-proj-") || k.startsWith("sk-svcacct-")) return "openai";
  return null;
}
