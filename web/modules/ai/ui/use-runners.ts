import { useQuery } from "@tanstack/react-query";
import { reasonOf } from "~/shared/server/answers";
import { api, pageReview } from "~/shared/server/api";
import {
  accountsQuery,
  agentsQuery,
  aiRunsQuery,
  claudeAuthQuery,
  codexAuthQuery,
  queryClient,
  repoAiNowQuery,
} from "~/shared/server/query";
import type { KeyProvider } from "~/shared/server/wire";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import type { Option } from "~/ui/Select";
import { aiOf, runnerNamed, runnerOfAi, runnerOfPrefs, runnersOf } from "../runners";

/** Everything set up to run AI, and which of it runs everywhere. */
export function useRunners() {
  const prefs = useStore((s) => s.prefs);
  const claude = useQuery(claudeAuthQuery).data ?? null;
  const codex = useQuery(codexAuthQuery).data ?? null;
  const accounts = useQuery(accountsQuery).data?.accounts ?? [];
  const agents = useQuery(agentsQuery).data ?? [];
  const runs = useQuery(aiRunsQuery).data;
  const keys: KeyProvider[] = [];
  if (claude?.hasKey) keys.push("anthropic");
  if (codex?.hasKey) keys.push("openai");
  if (prefs.nitUrl.trim()) keys.push("compatible");
  return {
    runners: runnersOf({ accounts, keys, agents, prefs }),
    everywhere: runnerOfPrefs(prefs, runs?.chosen),
    claude,
    codex,
    accounts,
    runs,
  };
}

/** The choice that leaves a review to the primary of its scope. */
const PRIMARY = "primary";

/** What runs AI in the open review: its scope's primary, or one picked for this review alone. */
export function useReviewRunner() {
  const { runners, everywhere, claude, codex } = useRunners();
  const notifications = useService(INotificationService);
  const now = useQuery(repoAiNowQuery(pageReview)).data;
  const primary = runnerNamed(runners, runnerOfAi(now?.ai) ?? everywhere);
  const picked = runnerOfAi(now?.pick);
  const isHere = (id: string) => (id === "claude" ? claude?.installed : id === "codex" ? codex?.installed : true);
  const others = runners.filter((r) => r.id === picked || (r.id !== primary.id && isHere(r.id)));
  // Picked, and taken out of your accounts since: still what is chosen.
  if (picked && !others.some((r) => r.id === picked)) others.push(runnerNamed(runners, picked));
  const options: Option[] = [
    { value: PRIMARY, label: `${primary.name} · default` },
    ...others.map((r) => ({ value: r.id, label: r.name })),
  ];
  const pick = async (id: string) => {
    try {
      const next = await api.pickAi(aiOf(id === PRIMARY ? null : id));
      queryClient.setQueryData(repoAiNowQuery(pageReview).queryKey, next);
    } catch (e) {
      notifications.error("Couldn't change what runs AI here", { why: reasonOf(e) });
    }
  };
  return { value: picked ?? PRIMARY, options, pick };
}
