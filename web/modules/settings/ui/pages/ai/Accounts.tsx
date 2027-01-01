import { useQuery } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountAgent, AccountEntry, SignIn } from "~/shared/server/nit";
import { accountStatusQuery, accountsQuery, queryClient, repoAiQuery } from "~/shared/server/query";
import { Button } from "~/ui/Button";
import { Plus } from "~/ui/icons";
import { Disclosure } from "~/ui/marks";
import { useWork } from "~/ui/use-work";
import { Status } from "../../controls/CheckAgain";
import { FIELD, Segmented } from "../../controls/fields";
import { Card, Example, Pending, Row, Section } from "../../controls/layout";

const AGENTS = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
] as const;

const SIGN_INS = [
  { value: "account", label: "Browser login" },
  { value: "api-key", label: "API key" },
] as const;

/** What each agent's fields take, by example. */
const EXAMPLES = {
  claude: { key: "sk-ant-…", folder: "~/.claude-work" },
  codex: { key: "sk-…", folder: "~/.codex-work" },
};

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
  const [isAdding, setAdding] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const accounts = q.data?.accounts;
  const close = () => {
    flushSync(() => setAdding(false));
    opener.current?.focus();
  };
  return (
    <Section
      title="Accounts"
      about="More logins and API keys for reviews, such as one for work. Pick who uses them under Reviews in nit."
      action={
        accounts && !isAdding ? (
          <Button ref={opener} onClick={() => setAdding(true)}>
            <Plus width={14} height={14} />
            Add account
          </Button>
        ) : null
      }
    >
      {!accounts && !q.error ? (
        <Pending labels={["Accounts"]} />
      ) : (
        <Card>
          {accounts?.map((account) => (
            <AccountRow key={account.name} account={account} />
          ))}
          {accounts ? null : (
            <Row label="Accounts" failed={{ said: "Couldn't read your accounts.", retry: () => void q.refetch() }} />
          )}
          {accounts?.length === 0 && !isAdding ? (
            <Row
              label="No other accounts"
              doc="Reviews use your own Claude Code and Codex logins."
              find="add new account login api key"
            />
          ) : null}
          {accounts && isAdding ? <AddAccount taken={accounts.map((account) => account.name)} onClose={close} /> : null}
        </Card>
      )}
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

/** An account being added: its name, its agent, and how it signs in. It closes once the account is there. */
function AddAccount({ taken, onClose }: { taken: string[]; onClose: () => void }) {
  const [typedName, setName] = useState("");
  const [agent, setAgent] = useState<AccountAgent>("claude");
  const [way, setWay] = useState<SignIn>("account");
  const [key, setKey] = useState("");
  const [folder, setFolder] = useState("");
  const [isFolderOpen, setFolderOpen] = useState(false);
  const saving = useWork();
  const login = useSignIn();
  const nameField = useRef<HTMLInputElement>(null);
  const nameProblem = useId();
  useEffect(() => nameField.current?.focus(), []);
  const name = typedName.trim();
  const isKey = way === "api-key";
  const problem = taken.includes(name)
    ? `There is an account named ${name} already.`
    : name && !/^[A-Za-z0-9_-]+$/.test(name)
      ? "Use letters, digits, - and _."
      : null;
  const error = saving.error ?? login.error;
  const isReady = !!name && !problem && (!isKey || !!key.trim());
  const add = () => {
    saving.clear();
    login.clear();
    if (!isKey) return login.signIn(name, { agent, folder: folder.trim() }, onClose);
    saving.start(async () => {
      keep(await api.saveAccount(name, { agent, "sign-in": way }, key.trim()), name);
      onClose();
    });
  };
  return (
    <form
      aria-label="Add an account"
      onSubmit={(e) => {
        e.preventDefault();
        if (isReady && !saving.isBusy() && !login.isBusy()) add();
      }}
    >
      <fieldset disabled={saving.isWorking || login.isWorking} className="min-w-0 divide-y divide-line-soft">
        <Row
          wide
          label="Name"
          doc="What you pick it by, such as work."
          hint={
            problem ? (
              <span id={nameProblem} role="alert" className="text-red-ink">
                {problem}
              </span>
            ) : undefined
          }
        >
          <input
            ref={nameField}
            aria-label="Account name"
            aria-invalid={!!problem}
            aria-describedby={problem ? nameProblem : undefined}
            value={typedName}
            onChange={(e) => setName(e.target.value)}
            autoComplete="off"
            spellCheck={false}
            className={`${FIELD} w-full`}
          />
        </Row>
        <Row label="Agent">
          <Segmented label="Agent" value={agent} options={AGENTS} onChange={setAgent} />
        </Row>
        <Row label="Sign in with">
          <Segmented label="Sign in with" value={way} options={SIGN_INS} onChange={setWay} />
        </Row>
        {isKey ? (
          <Row wide label="API key" doc="Kept in your keychain, never in config.toml.">
            <input
              type="password"
              aria-label="API key"
              value={key}
              onChange={(e) => setKey(e.target.value)}
              placeholder={EXAMPLES[agent].key}
              autoComplete="off"
              spellCheck={false}
              className={`${FIELD} w-full font-mono text-caption`}
            />
          </Row>
        ) : (
          <div className="py-3">
            <button
              type="button"
              aria-expanded={isFolderOpen}
              onClick={() => {
                // Closed, it is nit's own folder again: a path out of sight is never sent.
                setFolder("");
                setFolderOpen(!isFolderOpen);
              }}
              className="flex items-center gap-1 rounded-chip text-caption font-medium text-ink-2 outline-none hover:text-ink focus-visible:shadow-focus-field"
            >
              <Disclosure open={isFolderOpen} />
              Use a login folder you already have
              <span className="font-normal text-ink-3">optional</span>
            </button>
            {isFolderOpen ? (
              <input
                aria-label="Login folder"
                value={folder}
                onChange={(e) => setFolder(e.target.value)}
                placeholder={EXAMPLES[agent].folder}
                autoComplete="off"
                spellCheck={false}
                className={`${FIELD} mt-2 w-full font-mono text-caption`}
              />
            ) : null}
          </div>
        )}
      </fieldset>
      <Example>
        <div className="flex items-center justify-end gap-2">
          {error ? (
            <p role="alert" className="min-w-0 flex-1 text-caption text-pretty text-red-ink">
              {reasonOf(error)}
            </p>
          ) : null}
          {login.isWorking ? (
            <Waiting onCancel={login.cancel} />
          ) : (
            <>
              <Button onClick={onClose}>Cancel</Button>
              <Button type="submit" tone="primary" loading={saving.isSlow} disabled={!isReady}>
                {isKey ? "Add account" : `Sign in with ${agentName(agent)}`}
              </Button>
            </>
          )}
        </div>
      </Example>
    </form>
  );
}
