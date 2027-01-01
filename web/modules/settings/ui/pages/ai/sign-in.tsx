import { useEffect, useRef } from "react";
import { api } from "~/shared/server/api";
import type { AccountAgent, AccountEntry } from "~/shared/server/nit";
import { accountStatusQuery, accountsQuery, aiRunsQuery, queryClient, repoAiQuery } from "~/shared/server/query";
import { Button } from "~/ui/Button";
import { useWork } from "~/ui/use-work";

/** Shows the accounts as a change left them, and asks again what each one decides. */
export const keep = (list: { accounts: AccountEntry[] }, name: string) => {
  queryClient.setQueryData(accountsQuery.queryKey, list);
  void queryClient.invalidateQueries({ queryKey: accountStatusQuery(name).queryKey });
  void queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey });
  void queryClient.invalidateQueries({ queryKey: aiRunsQuery.queryKey });
};

/** A login under way: it waits for you to finish in the browser, until you cancel it or leave. */
export function useSignIn() {
  const work = useWork();
  const waiting = useRef<AbortController>(null);
  const cancel = () => waiting.current?.abort();
  useEffect(() => () => waiting.current?.abort(), []);
  const signIn = (name: string, account: { agent: AccountAgent; folder: string }, onDone?: () => void) => {
    const stop = new AbortController();
    waiting.current = stop;
    work.start(async () => {
      try {
        keep(await api.signInAccount(name, account, stop.signal), name);
        onDone?.();
      } catch (e) {
        if (!stop.signal.aborted) throw e;
      }
    });
  };
  return { ...work, signIn, cancel };
}

export function Waiting({ onCancel }: { onCancel: () => void }) {
  return (
    <output className="flex items-center gap-2 text-caption text-ink-2">
      Finish signing in in your browser.
      <Button tone="ghost" size="sm" onClick={onCancel}>
        Cancel
      </Button>
    </output>
  );
}
