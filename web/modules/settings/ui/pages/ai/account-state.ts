import { useQuery } from "@tanstack/react-query";
import type { Runner } from "~/modules/ai/runners";
import type { useRunners } from "~/modules/ai/ui/use-runners";
import type { AccountEntry } from "~/shared/server/nit";
import { accountStatusQuery } from "~/shared/server/query";
import { authStatus } from "../../../engine";

/** How an account is doing, as a dot's colour and a few words. */
export type AccountState = { tone: string; text: string };

/** How your own Claude Code or Codex login is doing; nothing to say of a key or another agent. */
export function ownStatus({ id, name }: Runner, { claude, codex }: ReturnType<typeof useRunners>): AccountState | null {
  return id === "claude" || id === "codex" ? authStatus(name, id === "claude" ? claude : codex, false) : null;
}

/** One of nit's accounts: whether its login is in, as whom, and what it lacks. */
export function useAccount({ name, agent, provider, model, signIn, signedInAs }: AccountEntry) {
  const isKey = signIn === "api-key" || agent === "nit";
  const q = useQuery({ ...accountStatusQuery(name), enabled: !isKey });
  const now = q.data;
  const isOther = !!signedInAs && !!now?.account && signedInAs.toLowerCase() !== now.account.toLowerCase();
  const isOut = !!now && !now.loggedIn;
  // Only Anthropic has a default nit knows.
  const isModelMissing = agent === "nit" && provider !== "anthropic" && !model;
  const warn = (text: string) => ({ tone: "bg-orange", text });
  const login = () => {
    if (!now) return { tone: "bg-ink-3", text: q.error ? "Couldn't check" : "Checking…" };
    if (!now.installed) return warn("Not installed");
    if (isOut) return warn("Not signed in");
    return isOther ? warn("Signed in as someone else") : { tone: "bg-green", text: now.account ?? "Signed in" };
  };
  const state: AccountState | null = isModelMissing ? warn("Needs a model") : isKey ? null : login();
  return { isKey, now, isOther, canSignIn: !!now?.installed && (isOut || isOther), state, check: q.refetch };
}
