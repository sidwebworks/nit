import { useQuery } from "@tanstack/react-query";
import { useId, useState } from "react";
import { aiOf, prefsOf, type Runner, runnerNamed, runnerOfAi } from "~/modules/ai/runners";
import { AgentMark } from "~/modules/ai/ui/AgentLogo";
import { useRunners } from "~/modules/ai/ui/use-runners";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountEntry, RepoAi } from "~/shared/server/nit";
import { accountsQuery, launchpadQuery, queryClient, repoAiNowQuery, repoAiQuery } from "~/shared/server/query";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { Button, IconButton } from "~/ui/Button";
import { Plus, Settings } from "~/ui/icons";
import { useWork } from "~/ui/use-work";
import { EVERYWHERE, findScopes, reviewOf, type Scope, scopesOf, typedScope, widerScope } from "../../../scopes";
import { Status } from "../../controls/CheckAgain";
import { Card, ChoiceRow, Pending, Row, Section } from "../../controls/layout";
import { ScopeSelect } from "../../controls/ScopeSelect";
import { AccountDrawer } from "./AccountDrawer";
import { AddAccount } from "./AddAccount";
import { type AccountState, ownStatus, useAccount } from "./account-state";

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
 * review can make another for itself. Each opens in a drawer, where its sign-in and its model are.
 */
export function Accounts() {
  const listQ = useQuery(accountsQuery);
  const scopedQ = useQuery(repoAiQuery);
  const known = useRunners();
  const preferences = useService(IPreferencesService);
  const [of, setOf] = useState("");
  const [isAdding, setAdding] = useState(false);
  const [opened, setOpened] = useState<string | null>(null);
  const group = useId();
  const primary = usePrimary(of, known);
  const failed = listQ.error ?? scopedQ.error;
  const added = (id: string, needsModel: boolean) => {
    // Nothing could run AI until now: this is what was missing.
    if (known.runs?.runs === null) preferences.updatePreferences(prefsOf(id));
    setAdding(false);
    if (needsModel) setOpened(id);
  };
  // Taken out while it ran everywhere: nit chooses again. A scope that names it stays off instead,
  // as another login could be the wrong one there.
  const removed = (id: string) => {
    setOpened(null);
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
              mark={<AgentMark logo={runnerNamed(known.runners, primary.followed).logo} />}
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
              onOpen: () => setOpened(runner.id),
            };
            return one ? (
              <AccountRow key={runner.id} {...row} account={one} />
            ) : (
              <RunnerRow key={runner.id} {...row} status={ownStatus(runner, known)} />
            );
          })}
        </Card>
      </Section>
      <AccountDrawer
        id={opened}
        known={known}
        scope={shown}
        own={primary.own}
        isChosen={opened === chosen}
        onSaveOwn={primary.save}
        onChoose={primary.make}
        onRemoved={removed}
        onClose={() => setOpened(null)}
      />
      <AddAccount
        open={isAdding}
        taken={known.accounts.map((a) => a.name)}
        onAdded={added}
        onClose={() => setAdding(false)}
      />
    </>
  );
}

type RunnerRow = {
  runner: Runner;
  group: string;
  why: string | null;
  isChosen: boolean;
  onChoose: () => void;
  onOpen: () => void;
};

/** One thing that runs AI: picking it is a click on it, and its settings are behind the gear. */
function RunnerRow({ runner, why, onOpen, status, ...choice }: RunnerRow & { status: AccountState | null }) {
  const { name, says, logo } = runner;
  return (
    <ChoiceRow
      {...choice}
      label={name}
      mark={<AgentMark logo={logo} />}
      kind={says}
      find="run ai with reviewer account sign in login status subscription api key provider agent acp model effort"
      hint={why}
    >
      {status ? <Status tone={status.tone} text={status.text} /> : null}
      <IconButton label={`Configure ${name}`} side="top" className="-mr-1.5" onClick={onOpen}>
        <Settings width={16} height={16} />
      </IconButton>
    </ChoiceRow>
  );
}

/** An account of nit's: whether its login is in is asked for each. */
function AccountRow({ account, ...row }: RunnerRow & { account: AccountEntry }) {
  return <RunnerRow {...row} status={useAccount(account).state} />;
}
