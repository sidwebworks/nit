import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { aiOf, prefsOf, type Runner, runnerNamed, runnerOfAi } from "~/modules/ai/runners";
import { useRunners } from "~/modules/ai/ui/use-runners";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountEntry, RepoAi } from "~/shared/server/nit";
import {
  accountStatusQuery,
  accountsQuery,
  claudeAuthQuery,
  codexAuthQuery,
  compatibleKeyQuery,
  launchpadQuery,
  queryClient,
  repoAiNowQuery,
  repoAiQuery,
} from "~/shared/server/query";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { Plus } from "~/ui/icons";
import { Chip } from "~/ui/marks";
import { useWork } from "~/ui/use-work";
import { EVERYWHERE, reviewOf, type Scope, scopesOf, typedScope, widerScope } from "../../../ai-scopes";
import { type Auth, authStatus } from "../../../engine";
import type { Def } from "../../../settings-defs";
import { Status } from "../../controls/CheckAgain";
import { Card, Cmd, Pending, Row, Section } from "../../controls/layout";
import { AddAccount } from "./AddAccount";
import { ModelRow } from "./Model";
import { PrimaryChoices, ScopedChoices, Under } from "./PrimaryChoices";
import { ScopeSelect } from "./ScopeSelect";
import { keep, useSignIn, Waiting } from "./sign-in";

/** The saved override of the scope `key`, when it sets something. */
const savedFor = (repos: { key: string; ai: RepoAi }[], key: string | undefined) =>
  key ? repos.find((entry) => entry.key.toLowerCase() === key.toLowerCase())?.ai : undefined;

/** What runs AI for `of` (a scope's key, empty for everywhere), and making another its primary. */
function usePrimary(of: string, known: ReturnType<typeof useRunners>) {
  const preferences = useService(IPreferencesService);
  const reviews = useQuery(launchpadQuery).data?.reviews ?? [];
  const repos = useQuery(repoAiQuery).data?.repos ?? [];
  const scopes = scopesOf(
    repos.map((entry) => entry.key),
    reviews,
  );
  const now = useQuery(repoAiNowQuery(of ? reviewOf(of, reviews) : null)).data;
  const saving = useWork();
  const wider = of ? widerScope(of, scopes, reviews) : null;
  const own = savedFor(repos, of);
  const widerAi = savedFor(repos, wider?.key);
  // The narrowest scope that sets anything decides alone; what it leaves out is everywhere's.
  const id = runnerOfAi(own ?? widerAi) ?? known.everywhere;
  // A review that picked its own says nothing of its scope.
  const runs = of ? (now && !now.pick ? now.effective : undefined) : known.runs;
  const save = (ai: RepoAi) =>
    saving.start(async () => {
      queryClient.setQueryData(repoAiQuery.queryKey, await api.saveRepoAi(of, ai));
      // Not waited for: it asks the agent who it is, and a choice made meanwhile would be dropped.
      void queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey });
    });
  return {
    scopes,
    id,
    own,
    follows: wider?.name ?? "everywhere",
    why: runs && runs.runs === null ? runs.why : null,
    error: saving.error,
    save,
    make: (next: string) => (of ? save(aiOf(next)) : preferences.updatePreferences(prefsOf(next))),
  };
}

/**
 * Everything that can run AI in nit, in one list: your own Claude Code and Codex logins, more
 * accounts and API keys, and other agents. One is primary, everywhere or for a scope; a review can
 * pick another for itself.
 */
export function Accounts() {
  const listQ = useQuery(accountsQuery);
  const scopedQ = useQuery(repoAiQuery);
  const known = useRunners();
  const preferences = useService(IPreferencesService);
  const [of, setOf] = useState("");
  const [isAdding, setAdding] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const primary = usePrimary(of, known);
  const isRead = !!listQ.data && !!scopedQ.data;
  const failed = listQ.error ?? scopedQ.error;
  const close = () => {
    flushSync(() => setAdding(false));
    opener.current?.focus();
  };
  const added = (id: string) => {
    // Nothing could run AI until now: this is what was missing.
    if (known.runs?.runs === null) preferences.updatePreferences(prefsOf(id));
    close();
  };
  // Taken out while it ran everywhere: nit chooses again. A scope that names it stays off instead,
  // as another login could be the wrong one there.
  const removed = (id: string) => {
    if (id === known.everywhere) preferences.updatePreferences({ aiAccount: "", reviewer: "auto" });
  };
  const shown = of ? (primary.scopes.find((s) => s.key === of) ?? typedScope(of) ?? EVERYWHERE) : EVERYWHERE;
  // An agent that isn't on this machine has nothing to offer, unless it is the one chosen.
  const isGone = (id: string) =>
    (id === "claude" && known.claude?.installed === false) || (id === "codex" && known.codex?.installed === false);
  const here = known.runners.filter((r) => r.id === primary.id || !isGone(r.id));
  const runners = here.some((r) => r.id === primary.id) ? here : [runnerNamed(known.runners, primary.id), ...here];
  return (
    <Section
      title="Accounts"
      about="What answers, co-reviews and applies comments in nit. The primary one does, unless you pick another in a review."
      action={
        <div className="flex shrink-0 items-center gap-2">
          <ScopeSelect
            shown={shown}
            scopes={
              primary.scopes.includes(shown) || shown === EVERYWHERE ? primary.scopes : [shown, ...primary.scopes]
            }
            onChange={setOf}
          />
          {isRead && !isAdding ? (
            <Button ref={opener} onClick={() => setAdding(true)}>
              <Plus width={14} height={14} />
              Add account
            </Button>
          ) : null}
        </div>
      }
    >
      {failed && !isRead ? (
        <Card>
          <Row
            label="Accounts"
            failed={{
              said: "Couldn't read your accounts.",
              retry: () => void Promise.all([listQ.refetch(), scopedQ.refetch()]),
            }}
          />
        </Card>
      ) : !isRead ? (
        <Pending labels={["Claude Code", "Codex"]} />
      ) : (
        <Card>
          {shown === EVERYWHERE ? null : <ScopeRow scope={shown} primary={primary} />}
          {runners.map((runner) => {
            const isPrimary = runner.id === primary.id;
            const account = known.accounts.find((a) => `account:${a.name}` === runner.id);
            const row = {
              runner,
              why: isPrimary ? primary.why : null,
              mark: isPrimary ? (
                <Chip tone="accent" className="ml-2">
                  Primary
                </Chip>
              ) : (
                <Button
                  tone="ghost"
                  size="sm"
                  aria-label={`Make ${runner.name} primary`}
                  onClick={() => primary.make(runner.id)}
                >
                  Make primary
                </Button>
              ),
              onRemoved: () => removed(runner.id),
            };
            return (
              <div key={runner.id} className="divide-y divide-line-soft">
                {account ? (
                  <AccountRow {...row} account={account} />
                ) : (
                  <OwnRow {...row} claude={known.claude} codex={known.codex} />
                )}
                {account && (isPrimary || account.agent === "nit") ? (
                  <Under>
                    <AccountModel account={account} />
                  </Under>
                ) : null}
                {isPrimary && !of ? (
                  <Under>
                    <PrimaryChoices id={runner.id} known={known} />
                  </Under>
                ) : isPrimary && primary.own ? (
                  <Under>
                    <ScopedChoices
                      key={of}
                      ai={primary.own}
                      agent={account?.agent ?? agentOf(runner.id)}
                      onSave={primary.save}
                    />
                  </Under>
                ) : null}
              </div>
            );
          })}
          {isAdding ? <AddAccount taken={known.accounts.map((a) => a.name)} onAdded={added} onCancel={close} /> : null}
        </Card>
      )}
    </Section>
  );
}

/** Which table of an override holds the choices of a runner that isn't an account. */
const agentOf = (id: string) =>
  id.startsWith("key:") ? "nit" : id.startsWith("acp") ? "acp" : id === "codex" ? "codex" : "claude";

/** Whether the scope has a primary of its own, and the way back to the one it would follow. */
function ScopeRow({ scope, primary }: { scope: Scope; primary: ReturnType<typeof usePrimary> }) {
  const { own, follows, error, save } = primary;
  return (
    <Row
      label={scope.name}
      doc={
        own
          ? `Has its own primary account, and doesn't follow ${follows}.`
          : `Follows ${follows}. Make another primary to change it here.`
      }
      find="repository organization folder scope override"
      hint={
        error ? (
          <span role="alert" className="whitespace-normal text-red-ink">
            {reasonOf(error)}
          </span>
        ) : undefined
      }
    >
      {own ? (
        <Button size="sm" onClick={() => save(aiOf(null))}>
          Follow {follows}
        </Button>
      ) : null}
    </Row>
  );
}

type RunnerRow = { runner: Runner; why: string | null; mark: ReactNode; onRemoved: () => void };

const Why = ({ children }: { children: ReactNode }) => (
  <span className="whitespace-normal text-orange-ink">{children}</span>
);

/** What to do about a login of yours that can't run: install it, or sign in. */
function fixFor(id: string, auth: Auth): ReactNode {
  if (!auth || (auth.installed && auth.loggedIn)) return null;
  if (id === "claude")
    return auth.installed ? (
      <>
        Run <Cmd>claude</Cmd>, then <Cmd>/login</Cmd>
      </>
    ) : (
      "Install Claude Code, then sign in"
    );
  return auth.installed ? (
    <>
      Run <Cmd>codex login</Cmd>
    </>
  ) : (
    <>
      Install it: <Cmd>npm i -g @openai/codex</Cmd>
    </>
  );
}

/** Taking out a key saved without a name, or the command of an agent of yours. */
const REMOVE: Record<string, (preferences: IPreferencesService) => Promise<unknown>> = {
  "key:anthropic": async () => {
    await api.saveClaudeKey(null);
    await queryClient.invalidateQueries({ queryKey: claudeAuthQuery.queryKey });
  },
  "key:openai": async () => {
    await api.saveCodexKey(null);
    await queryClient.invalidateQueries({ queryKey: codexAuthQuery.queryKey });
  },
  "key:compatible": async (preferences) => {
    queryClient.setQueryData(compatibleKeyQuery.queryKey, await api.saveCompatibleKey(null));
    preferences.updatePreferences({ nitUrl: "" });
  },
  acp: async (preferences) => preferences.updatePreferences({ acpCommand: "" }),
};

/** One that isn't an account of nit's: your own login, a key saved without a name, or an agent. */
function OwnRow({ runner, why, mark, onRemoved, claude, codex }: RunnerRow & { claude: Auth; codex: Auth }) {
  const preferences = useService(IPreferencesService);
  const saving = useWork();
  const { id, name, says } = runner;
  const query = id === "claude" ? claudeAuthQuery : id === "codex" ? codexAuthQuery : null;
  const auth = id === "claude" ? claude : codex;
  const remove = REMOVE[id];
  const fix = query ? fixFor(id, auth) : null;
  const hint = saving.error ? reasonOf(saving.error) : (fix ?? why);
  return (
    <Row
      label={name}
      doc={says}
      find="run ai with reviewer primary account sign in login status subscription api key provider agent acp"
      hint={hint ? <Why>{hint}</Why> : undefined}
    >
      {query ? (
        <Status
          {...authStatus(name, auth, false)}
          onCheck={() => queryClient.refetchQueries({ queryKey: query.queryKey })}
        />
      ) : null}
      {mark}
      {remove ? (
        <Button
          tone="ghost"
          size="sm"
          className="-mr-1.5"
          aria-label={`Remove ${name}`}
          onClick={() =>
            saving.start(async () => {
              await remove(preferences);
              onRemoved();
            })
          }
        >
          Remove
        </Button>
      ) : null}
    </Row>
  );
}

/** What `saveAccount` takes, from an account as the list has it. */
const settingsOf = (a: AccountEntry) => ({
  agent: a.agent,
  provider: a.provider,
  url: a.url,
  model: a.model,
  folder: a.folder,
  "sign-in": a.signIn,
  ...(a.signedInAs ? { "signed-in-as": a.signedInAs } : {}),
});

/** An account's own model: another provider has other ones, so it isn't shared. */
function AccountModel({ account }: { account: AccountEntry }) {
  const saving = useWork();
  const { name, agent, provider, model } = account;
  const from = agent === "claude" ? "Claude Code" : agent === "codex" ? "Codex" : "the provider";
  const isOwnDefault = agent !== "nit" || provider === "anthropic";
  const def: Def = {
    label: "Model",
    doc: saving.error ? reasonOf(saving.error) : `As ${from} names it.`,
    find: "model",
    control: { type: "text", placeholder: isOwnDefault ? "Default" : "Its name" },
    default: "",
    get: () => model,
    set: (next) =>
      saving.start(async () =>
        keep(await api.saveAccount(name, { ...settingsOf(account), model: String(next) }), name),
      ),
  };
  return (
    <ModelRow
      source={agent === "nit" ? provider : agent}
      account={agent === "nit" ? name : undefined}
      def={def}
      ready
      asked={name}
    />
  );
}

function AccountRow({ runner, why, mark, onRemoved, account }: RunnerRow & { account: AccountEntry }) {
  const { name, agent, provider, folder, model, signIn: way, signedInAs } = account;
  const isKey = way === "api-key" || agent === "nit";
  const q = useQuery({ ...accountStatusQuery(name), enabled: !isKey });
  const login = useSignIn();
  const saving = useWork();
  const now = q.data;
  const isOther = !!signedInAs && !!now?.account && signedInAs.toLowerCase() !== now.account.toLowerCase();
  const isOut = !!now && !now.loggedIn;
  // Only Anthropic has a default nit knows.
  const isModelMissing = agent === "nit" && provider !== "anthropic" && !model;
  const error = login.error ?? saving.error;
  const use = (who: string) =>
    saving.start(async () => keep(await api.saveAccount(name, { ...settingsOf(account), "signed-in-as": who }), name));
  const remove = () =>
    saving.start(async () => {
      keep(await api.saveAccount(name, null), name);
      onRemoved();
    });
  const state = !now
    ? { tone: "bg-ink-3", text: q.error ? "Couldn't check" : "Checking…" }
    : !now.installed
      ? { tone: "bg-orange", text: "Not installed" }
      : isOut
        ? { tone: "bg-orange", text: "Not signed in" }
        : { tone: isOther ? "bg-orange" : "bg-green", text: now.account ?? "Signed in" };
  return (
    <Row
      label={name}
      doc={runner.says}
      find={`account login api key ${agent}`}
      hint={
        error ? (
          <span role="alert" className="whitespace-normal text-red-ink">
            {reasonOf(error)}
          </span>
        ) : isOther ? (
          <Why>
            Set up for {signedInAs}, but its folder is signed in as {now.account}. Reviews with it are off.
          </Why>
        ) : why ? (
          <Why>{why}</Why>
        ) : undefined
      }
    >
      {login.isWorking ? (
        <Waiting onCancel={login.cancel} />
      ) : (
        <>
          {isModelMissing ? <Status tone="bg-orange" text="Pick a model" /> : isKey ? null : <Status {...state} />}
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
          {mark}
          <Button tone="ghost" size="sm" className="-mr-1.5" aria-label={`Remove ${name}`} onClick={remove}>
            Remove
          </Button>
        </>
      )}
    </Row>
  );
}
