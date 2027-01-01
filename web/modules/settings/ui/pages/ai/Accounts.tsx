import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountAgent, AccountEntry, SignIn } from "~/shared/server/nit";
import { accountsQuery, queryClient } from "~/shared/server/query";
import { Button } from "~/ui/Button";
import { Field } from "~/ui/Field";
import { Select } from "~/ui/Select";
import { useWork } from "~/ui/use-work";
import { Card, Example, Row, Section } from "../../controls/layout";

const AGENTS = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;

const SIGN_INS = [
  { value: "account", label: "Login folder" },
  { value: "api-key", label: "API key" },
] as const;

/** What the empty field shows. */
const PLACEHOLDERS = {
  claude: { account: "~/.claude-work", "api-key": "sk-ant-…" },
  codex: { account: "~/.codex-work", "api-key": "sk-…" },
};

const how = (account: AccountEntry) =>
  account.signIn === "api-key" ? "API key" : account.folder || "its default login";

/**
 * The logins nit may run an agent under (`[accounts]`): an agent, and the folder it keeps its login
 * in or an API key. A repository names one with `account = "<name>"` under `[repo."…".ai]`.
 */
export function Accounts() {
  const q = useQuery(accountsQuery);
  const [name, setName] = useState("");
  const [agent, setAgent] = useState<AccountAgent>("claude");
  const [signIn, setSignIn] = useState<SignIn>("account");
  const [secret, setSecret] = useState("");
  const saving = useWork();
  const accounts = q.data?.accounts ?? [];
  const isKey = signIn === "api-key";
  const isTaken = accounts.some((account) => account.name === name.trim());
  const save = () =>
    saving.start(async () => {
      const value = secret.trim();
      const account = isKey ? { agent, "sign-in": signIn } : { agent, folder: value };
      queryClient.setQueryData(
        accountsQuery.queryKey,
        await api.saveAccount(name.trim(), account, isKey ? value : undefined),
      );
      setName("");
      setSecret("");
    });
  const remove = (account: AccountEntry) =>
    saving.start(async () => {
      queryClient.setQueryData(accountsQuery.queryKey, await api.saveAccount(account.name, null));
    });
  return (
    <Section
      title="Accounts"
      about={
        'Another login or API key for an agent. A repository names one with account = "<name>" under [repo."…".ai].'
      }
    >
      <Card>
        {accounts.map((account) => (
          <Row
            key={account.name}
            label={account.name}
            doc={`${AGENTS.find((a) => a.value === account.agent)?.label} · ${how(account)}`}
            find={`account login api key ${account.name} ${account.agent}`}
          >
            <Button
              tone="ghost"
              size="sm"
              className="-mr-1.5"
              aria-label={`Remove ${account.name}`}
              onClick={() => void remove(account)}
            >
              Remove
            </Button>
          </Row>
        ))}
        <Row label="Add an account" find="new account login api key">
          <Select label="Agent" value={agent} options={AGENTS} onChange={setAgent} />
          <Select
            label="Sign-in"
            value={signIn}
            options={SIGN_INS}
            onChange={(next) => {
              // A key never turns into the text of a folder.
              setSecret("");
              setSignIn(next);
            }}
          />
        </Row>
        <Example>
          <div className="flex items-center gap-2">
            <Field
              aria-label="Account name"
              className="w-32"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="work"
            />
            <Field
              key={signIn}
              type={isKey ? "password" : "text"}
              autoComplete="off"
              spellCheck={false}
              aria-label={isKey ? "API key" : "Login folder"}
              className="min-w-0 flex-1 font-mono"
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
              placeholder={PLACEHOLDERS[agent][signIn]}
            />
            <Button
              tone="primary"
              disabled={!name.trim() || !secret.trim() || isTaken || saving.isWorking}
              onClick={() => void save()}
            >
              Add account
            </Button>
          </div>
          {isTaken ? <p className="pt-2 text-caption text-ink-2">There is an account of that name already.</p> : null}
          {saving.error ? (
            <p role="alert" className="pt-2 text-caption text-red">
              {reasonOf(saving.error)}
            </p>
          ) : null}
        </Example>
      </Card>
    </Section>
  );
}
