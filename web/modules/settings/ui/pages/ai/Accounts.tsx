import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useId, useState } from "react";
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
import { useConfirm, useWork } from "~/ui/use-work";
import { type Auth, authStatus } from "../../../engine";
import { EVERYWHERE, findScopes, reviewOf, type Scope, scopesOf, typedScope, widerScope } from "../../../scopes";
import type { Def } from "../../../settings-defs";
import { Status } from "../../controls/CheckAgain";
import { Card, ChoiceRow, Cmd, Pending, Row, Section } from "../../controls/layout";
import { ScopeSelect } from "../../controls/ScopeSelect";
import { AddAccount } from "./AddAccount";
import { ModelRow } from "./Model";
import { PrimaryChoices, ScopedChoices } from "./PrimaryChoices";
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
    followed: runnerOfAi(widerAi) ?? known.everywhere,
    why: runs && runs.runs === null ? runs.why : null,
    error: saving.error,
    save,
    make: (next: string) => (of ? save(aiOf(next)) : preferences.updatePreferences(prefsOf(next))),
  };
}

/** The scopes with an account of their own; typing finds any other, or names one, to give it some. */
function aiScopes(scopes: Scope[], shown: Scope, typed: string) {
  const known = scopes.includes(shown) || shown === EVERYWHERE ? scopes : [shown, ...scopes];
  const found = findScopes([EVERYWHERE, ...known], typed);
  const others = found.filter((s) => s !== EVERYWHERE);
  // The one picked is listed before anything is chosen for it.
  const isListed = (s: Scope) => s.isSaved || s.key === shown.key;
  return [
    { label: "", items: found.filter((s) => s === EVERYWHERE) },
    { label: "Exceptions", items: others.filter(isListed) },
    { label: "Add an exception", items: typed.trim() ? others.filter((s) => !isListed(s)) : [] },
  ];
}

/** The choice that leaves a scope to what the wider one runs. */
const SAME = "same";

/**
 * Everything that can run AI in nit, as one choice: your own Claude Code and Codex logins, more
 * accounts and API keys, and other agents. The choice is for everywhere or for a scope, and a
 * review can make another for itself. The model of the one chosen is under the list.
 */
export function Accounts() {
  const listQ = useQuery(accountsQuery);
  const scopedQ = useQuery(repoAiQuery);
  const known = useRunners();
  const preferences = useService(IPreferencesService);
  const [of, setOf] = useState("");
  const [isAdding, setAdding] = useState(false);
  const group = useId();
  const primary = usePrimary(of, known);
  const failed = listQ.error ?? scopedQ.error;
  const added = (id: string) => {
    // Nothing could run AI until now: this is what was missing.
    if (known.runs?.runs === null) preferences.updatePreferences(prefsOf(id));
    setAdding(false);
  };
  // Taken out while it ran everywhere: nit chooses again. A scope that names it stays off instead,
  // as another login could be the wrong one there.
  const removed = (id: string) => {
    if (id === known.everywhere) preferences.updatePreferences({ aiAccount: "", reviewer: "auto" });
  };
  const shown = of ? (primary.scopes.find((s) => s.key === of) ?? typedScope(of) ?? EVERYWHERE) : EVERYWHERE;
  const chosen = of && !runnerOfAi(primary.own) ? SAME : primary.id;
  // An agent that isn't on this machine has nothing to offer, unless it is the one chosen.
  const isGone = (id: string) =>
    (id === "claude" && known.claude?.installed === false) || (id === "codex" && known.codex?.installed === false);
  const here = known.runners.filter((r) => r.id === primary.id || !isGone(r.id));
  const runners = here.some((r) => r.id === primary.id) ? here : [runnerNamed(known.runners, primary.id), ...here];
  const accountOf = (id: string) => known.accounts.find((a) => `account:${a.name}` === id);
  const account = accountOf(primary.id);
  if (!listQ.data || !scopedQ.data)
    return (
      <Section title="Accounts">
        {failed ? (
          <Card>
            <Row
              label="Accounts"
              failed={{
                said: "Couldn't read your accounts.",
                retry: () => void Promise.all([listQ.refetch(), scopedQ.refetch()]),
              }}
            />
          </Card>
        ) : (
          <Pending labels={["Claude Code", "Codex"]} />
        )}
      </Section>
    );
  return (
    <>
      <Section
        title="Accounts"
        about="Choose the one nit's AI runs on."
        action={
          <div className="flex shrink-0 items-center gap-2">
            <ScopeSelect
              label="Whose choices"
              shown={shown}
              groupsFor={(typed) => aiScopes(primary.scopes, shown, typed)}
              placeholder="Repository, organization or ~/folder…"
              empty="Type a repository (acme/shop), an organization (acme) or a folder (~/work)."
              onChange={setOf}
            />
            <Button onClick={() => setAdding(true)}>
              <Plus width={14} height={14} />
              Add account
            </Button>
          </div>
        }
      >
        {primary.error ? (
          <p role="alert" className="pb-2 text-caption text-pretty text-red-ink">
            {reasonOf(primary.error)}
          </p>
        ) : null}
        <Card>
          {of ? (
            <ChoiceRow
              group={group}
              label={`Same as ${primary.follows}`}
              kind={runnerNamed(known.runners, primary.followed).name}
              find="repository organization folder scope override"
              hint={chosen === SAME ? primary.why : null}
              isChosen={chosen === SAME}
              onChoose={() => primary.save(aiOf(null))}
            />
          ) : null}
          {runners.map((runner) => {
            const one = accountOf(runner.id);
            const row = {
              runner,
              group,
              why: runner.id === chosen ? primary.why : null,
              isChosen: runner.id === chosen,
              onChoose: () => primary.make(runner.id),
              onRemoved: () => removed(runner.id),
            };
            return one ? (
              <AccountRow key={runner.id} {...row} account={one} />
            ) : (
              <OwnRow key={runner.id} {...row} claude={known.claude} codex={known.codex} />
            );
          })}
        </Card>
      </Section>
      {!of || primary.own ? (
        <Section title="Model" about={`What ${runnerNamed(known.runners, primary.id).name} runs with.`}>
          <Card>
            {account ? <AccountModel key={account.name} account={account} /> : null}
            {primary.own ? (
              <ScopedChoices
                key={of}
                ai={primary.own}
                agent={account?.agent ?? agentOf(primary.id)}
                onSave={primary.save}
              />
            ) : (
              <PrimaryChoices id={primary.id} known={known} />
            )}
          </Card>
        </Section>
      ) : null}
      <AddAccount
        open={isAdding}
        taken={known.accounts.map((a) => a.name)}
        onAdded={added}
        onClose={() => setAdding(false)}
      />
    </>
  );
}

/** Which table of an override holds the choices of a runner that isn't an account. */
const agentOf = (id: string) =>
  id.startsWith("key:") ? "nit" : id.startsWith("acp") ? "acp" : id === "codex" ? "codex" : "claude";

type RunnerRow = {
  runner: Runner;
  group: string;
  why: string | null;
  isChosen: boolean;
  onChoose: () => void;
  onRemoved: () => void;
};

/** Takes a row out, once pressed again: a login nit made is signed out and its folder deleted. */
function Remove({ name, onRemove }: { name: string; onRemove: () => void }) {
  const removing = useConfirm({ isBrief: true });
  const { isAsking, press, leave } = removing;
  return (
    <Button
      size="sm"
      tone={isAsking ? "secondary" : "ghost"}
      className={isAsking ? "text-red-ink" : "opacity-0 group-focus-within/row:opacity-100 group-hover/row:opacity-100"}
      aria-label={isAsking ? `Remove ${name}?` : `Remove ${name}`}
      onClick={() => press(onRemove)}
      onBlur={leave}
    >
      {isAsking ? `Remove ${name}?` : "Remove"}
    </Button>
  );
}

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
function OwnRow({ runner, why, onRemoved, claude, codex, ...choice }: RunnerRow & { claude: Auth; codex: Auth }) {
  const preferences = useService(IPreferencesService);
  const saving = useWork();
  const { id, name, says } = runner;
  const query = id === "claude" ? claudeAuthQuery : id === "codex" ? codexAuthQuery : null;
  const auth = id === "claude" ? claude : codex;
  const status = authStatus(name, auth, false);
  const remove = REMOVE[id];
  const fix = query ? fixFor(id, auth) : null;
  return (
    <ChoiceRow
      {...choice}
      label={name}
      kind={says}
      find="run ai with reviewer account sign in login status subscription api key provider agent acp"
      hint={saving.error ? reasonOf(saving.error) : (fix ?? why)}
    >
      {remove ? (
        <Remove
          name={name}
          onRemove={() =>
            saving.start(async () => {
              await remove(preferences);
              onRemoved();
            })
          }
        />
      ) : null}
      {!query ? null : status.ok ? (
        <Status tone={status.tone} text={status.text} />
      ) : (
        <Status {...status} onCheck={() => queryClient.refetchQueries({ queryKey: query.queryKey })} />
      )}
    </ChoiceRow>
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
  const isOwnDefault = agent !== "nit" || provider === "anthropic";
  const def: Def = {
    label: "Model",
    doc: saving.error ? reasonOf(saving.error) : isOwnDefault ? "" : "Type the provider's name for it.",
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

function AccountRow({ runner, why, onRemoved, account, ...choice }: RunnerRow & { account: AccountEntry }) {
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
    <ChoiceRow
      {...choice}
      label={name}
      kind={runner.says}
      find="account login api key"
      hint={
        error
          ? reasonOf(error)
          : isOther
            ? `Set up for ${signedInAs}, but its folder is signed in as ${now.account}. Reviews with it are off.`
            : why
      }
    >
      {login.isWorking ? (
        <Waiting onCancel={login.cancel} />
      ) : (
        <>
          <Remove name={name} onRemove={remove} />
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
          {isModelMissing ? <Status tone="bg-orange" text="Needs a model" /> : isKey ? null : <Status {...state} />}
        </>
      )}
    </ChoiceRow>
  );
}
