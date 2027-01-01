import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountAgent, AccountEntry, SignIn } from "~/shared/server/nit";
import { accountStatusQuery, accountsQuery, queryClient, repoAiQuery } from "~/shared/server/query";
import { Button } from "~/ui/Button";
import { Field } from "~/ui/Field";
import { Select } from "~/ui/Select";
import { useWork } from "~/ui/use-work";
import { Status } from "../../controls/CheckAgain";
import { Card, Example, Row, Section } from "../../controls/layout";

const AGENTS = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;

const SIGN_INS = [
  { value: "account", label: "Login" },
  { value: "api-key", label: "API key" },
] as const;

const KEY_PLACEHOLDERS = { claude: "sk-ant-…", codex: "sk-…" };

export const agentName = (agent: AccountAgent) => AGENTS.find((a) => a.value === agent)?.label ?? agent;

/** Shows the accounts as a change left them, and asks again what each one decides. */
const keep = (list: { accounts: AccountEntry[] }, name: string) => {
  queryClient.setQueryData(accountsQuery.queryKey, list);
  void queryClient.invalidateQueries({ queryKey: accountStatusQuery(name).queryKey });
  void queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey });
};

/** A login under way: it waits for you to finish in the browser, until you cancel it or leave. */
function useSignIn() {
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

function Waiting({ onCancel }: { onCancel: () => void }) {
  return (
    <output className="flex items-center gap-2 text-caption text-ink-2">
      Finish signing in in your browser.
      <Button tone="ghost" size="sm" onClick={onCancel}>
        Cancel
      </Button>
    </output>
  );
}

/**
 * The logins nit may review with beside each agent's default one (`[accounts]`): a login folder of
 * its own, or an API key. A repository picks one under Reviews in nit.
 */
export function Accounts() {
  const q = useQuery(accountsQuery);
  const accounts = q.data?.accounts ?? [];
  return (
    <Section
      title="Accounts"
      about="More logins and API keys for reviews, such as one for work. Pick which repositories use one above. Your own Claude Code and Codex logins stay as they are."
    >
      <Card>
        {accounts.map((account) => (
          <AccountRow key={account.name} account={account} />
        ))}
        <AddAccount key="add" taken={accounts.map((account) => account.name)} />
      </Card>
    </Section>
  );
}

function AccountRow({ account }: { account: AccountEntry }) {
  const { name, agent, folder, signIn: way, signedInAs } = account;
  const isKey = way === "api-key";
  const q = useQuery({ ...accountStatusQuery(name), enabled: !isKey });
  const login = useSignIn();
  const saving = useWork();
  const now = q.data;
  const isOther = !!signedInAs && !!now?.account && signedInAs.toLowerCase() !== now.account.toLowerCase();
  const isOut = !!now && !now.loggedIn;
  const error = login.error ?? saving.error;
  const use = (who: string) =>
    saving.start(async () => keep(await api.saveAccount(name, { agent, folder, "signed-in-as": who }), name));
  const remove = () => saving.start(async () => keep(await api.saveAccount(name, null), name));
  return (
    <Row
      label={name}
      doc={[agentName(agent), isKey ? "API key" : folder ? null : "its default login"].filter(Boolean).join(" · ")}
      find={`account login api key ${agent}`}
      hint={
        error ? (
          <span role="alert" className="whitespace-normal text-red">
            {reasonOf(error)}
          </span>
        ) : isOther ? (
          <span className="whitespace-normal text-orange">
            Set up for {signedInAs}, but its folder is signed in as {now.account}. Reviews with it are off.
          </span>
        ) : undefined
      }
    >
      {login.isWorking ? (
        <Waiting onCancel={login.cancel} />
      ) : (
        <>
          {isKey ? null : (
            <Status
              tone={!now ? "bg-ink-3" : isOut || isOther ? "bg-orange" : "bg-green"}
              text={
                !now
                  ? q.error
                    ? "Couldn't check"
                    : "Checking…"
                  : !now.installed
                    ? `${agentName(agent)} isn't installed`
                    : isOut
                      ? "Not signed in"
                      : (now.account ?? "Signed in")
              }
            />
          )}
          {isOther && now.account ? (
            <Button size="sm" onClick={() => now.account && use(now.account)}>
              Use {now.account}
            </Button>
          ) : null}
          {folder && now?.installed && (isOut || isOther) ? (
            <Button size="sm" onClick={() => login.signIn(name, { agent, folder })}>
              Sign in
            </Button>
          ) : null}
          <Button tone="ghost" size="sm" className="-mr-1.5" aria-label={`Remove ${name}`} onClick={remove}>
            Remove
          </Button>
        </>
      )}
    </Row>
  );
}

function AddAccount({ taken }: { taken: string[] }) {
  const [name, setName] = useState("");
  const [agent, setAgent] = useState<AccountAgent>("claude");
  const [way, setWay] = useState<SignIn>("account");
  const [secret, setSecret] = useState("");
  const saving = useWork();
  const login = useSignIn();
  const isKey = way === "api-key";
  const isTaken = taken.includes(name.trim());
  const error = saving.error ?? login.error;
  const clear = () => {
    setName("");
    setSecret("");
  };
  const add = () => {
    const [id, value] = [name.trim(), secret.trim()];
    if (!isKey) return login.signIn(id, { agent, folder: value }, clear);
    saving.start(async () => {
      keep(await api.saveAccount(id, { agent, "sign-in": way }, value), id);
      clear();
    });
  };
  return (
    <>
      <Row label="Add an account" find="new account login api key">
        <Select label="Agent" value={agent} options={AGENTS} onChange={setAgent} />
        <Select
          label="Sign-in"
          value={way}
          options={SIGN_INS}
          onChange={(next) => {
            // A key never turns into the text of a folder.
            setSecret("");
            setWay(next);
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
            key={way}
            type={isKey ? "password" : "text"}
            autoComplete="off"
            spellCheck={false}
            aria-label={isKey ? "API key" : "Login folder"}
            className="min-w-0 flex-1 font-mono"
            value={secret}
            onChange={(e) => setSecret(e.target.value)}
            placeholder={isKey ? KEY_PLACEHOLDERS[agent] : "Folder (empty: nit makes one)"}
          />
          {login.isWorking ? (
            <Waiting onCancel={login.cancel} />
          ) : (
            <Button
              tone="primary"
              disabled={!name.trim() || (isKey && !secret.trim()) || isTaken || saving.isWorking}
              onClick={add}
            >
              {isKey ? "Add account" : "Sign in"}
            </Button>
          )}
        </div>
        {isTaken ? <p className="pt-2 text-caption text-ink-2">There is an account of that name already.</p> : null}
        {error ? (
          <p role="alert" className="pt-2 text-caption text-red">
            {reasonOf(error)}
          </p>
        ) : null}
      </Example>
    </>
  );
}
