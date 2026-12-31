import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountEntry } from "~/shared/server/nit";
import { accountsQuery, queryClient } from "~/shared/server/query";
import { Button } from "~/ui/Button";
import { Field } from "~/ui/Field";
import { Select } from "~/ui/Select";
import { useWork } from "~/ui/use-work";
import { Card, Row, Section } from "../../controls/layout";

const AGENTS = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;

/**
 * The logins nit may run an agent under (`[accounts]`): one agent and the folder it keeps its
 * login in. A repository names one with `account = "<name>"` under `[repo."…".ai]`.
 */
export function Accounts() {
  const q = useQuery(accountsQuery);
  const [name, setName] = useState("");
  const [agent, setAgent] = useState<"claude" | "codex">("claude");
  const [folder, setFolder] = useState("");
  const saving = useWork();
  const accounts = q.data?.accounts ?? [];
  const refresh = () => queryClient.invalidateQueries({ queryKey: accountsQuery.queryKey });
  const save = () =>
    saving.start(async () => {
      const at = name.trim();
      await api.setConfig(`accounts.${at}.agent`, agent);
      await api.setConfig(`accounts.${at}.folder`, folder.trim() || null);
      setName("");
      setFolder("");
      await refresh();
    });
  const remove = (account: AccountEntry) =>
    saving.start(async () => {
      await api.setConfig(`accounts.${account.name}.agent`, null);
      await api.setConfig(`accounts.${account.name}.folder`, null);
      await refresh();
    });
  return (
    <Section
      title="Accounts"
      about={'Another login for an agent. A repository names one with account = "<name>" under [repo."…".ai].'}
    >
      {accounts.length ? (
        <Card>
          {accounts.map((account) => (
            <Row
              key={account.name}
              label={account.name}
              doc={account.folder ? `${account.agent} · ${account.folder}` : account.agent}
              find={`account login ${account.name} ${account.agent}`}
            >
              <Button tone="ghost" size="sm" className="-mr-1.5" onClick={() => void remove(account)}>
                Remove
              </Button>
            </Row>
          ))}
        </Card>
      ) : null}
      <Card>
        <div className="flex flex-wrap items-center gap-2 py-2">
          <Field
            aria-label="Account name"
            className="w-32"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="work"
          />
          <Field
            aria-label="Login folder"
            className="w-56 font-mono"
            value={folder}
            onChange={(e) => setFolder(e.target.value)}
            placeholder="~/.claude-work"
          />
          <Select label="Agent" value={agent} options={AGENTS} onChange={setAgent} />
          <Button tone="primary" disabled={!name.trim() || saving.isWorking} onClick={() => void save()}>
            Add
          </Button>
        </div>
        {saving.error ? <p className="px-4 pb-3 text-caption text-red">{reasonOf(saving.error)}</p> : null}
      </Card>
    </Section>
  );
}
