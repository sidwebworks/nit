import { type ReactNode, useState } from "react";
import { type Runner, runnerNamed } from "~/modules/ai/runners";
import { AgentMark } from "~/modules/ai/ui/AgentLogo";
import type { useRunners } from "~/modules/ai/ui/use-runners";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountEntry, RepoAi } from "~/shared/server/nit";
import { claudeAuthQuery, codexAuthQuery, compatibleKeyQuery, queryClient } from "~/shared/server/query";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { Trash } from "~/ui/icons";
import { SidePanel, SidePanelBody } from "~/ui/SidePanel";
import { useConfirm, useWork } from "~/ui/use-work";
import type { Auth } from "../../../engine";
import { EVERYWHERE, type Scope } from "../../../scopes";
import type { Def } from "../../../settings-defs";
import { Status } from "../../controls/CheckAgain";
import { Card, Cmd, Find, Row, Section } from "../../controls/layout";
import { SecretField } from "../../controls/SecretField";
import { type AccountState, ownStatus, useAccount } from "./account-state";
import { ModelRow } from "./Model";
import { PrimaryChoices, ScopedChoices } from "./PrimaryChoices";
import { keep, useSignIn, Waiting } from "./sign-in";

type Known = ReturnType<typeof useRunners>;

type Body = {
  known: Known;
  /** Whose choice the list shows: everywhere's, or a repository's, an organization's or a folder's. */
  scope: Scope;
  /** What that scope sets for itself. */
  own: RepoAi | undefined;
  isChosen: boolean;
  onSaveOwn: (ai: RepoAi) => void;
  onChoose: (id: string) => void;
  onRemoved: (id: string) => void;
};

/** One account, in a drawer over the list: its sign-in, the model and effort it runs with, and taking it out. */
export function AccountDrawer({ id, onClose, ...body }: Body & { id: string | null; onClose: () => void }) {
  // The account stays drawn while the drawer leaves.
  const [shown, setShown] = useState(id);
  if (id !== null && id !== shown) setShown(id);
  const runner = shown ? runnerNamed(body.known.runners, shown) : null;
  return (
    <SidePanel
      open={id !== null}
      onOpenChange={(isOpen) => !isOpen && onClose()}
      title={runner?.name ?? ""}
      width="w-[480px]"
      staysOpen
    >
      <SidePanelBody className="px-5 pt-5 pb-6">
        {/* What is typed in Settings' search finds rows of the page, not these. */}
        <Find value="">
          <div data-look="roomy" className="@container/settings">
            {runner ? <AccountBody key={runner.id} runner={runner} {...body} /> : null}
          </div>
        </Find>
      </SidePanelBody>
    </SidePanel>
  );
}

function AccountBody({
  runner,
  known,
  scope,
  own,
  isChosen,
  onSaveOwn,
  onChoose,
  onRemoved,
}: Body & { runner: Runner }) {
  const { id } = runner;
  const account = known.accounts.find((a) => `account:${a.name}` === id);
  const isScoped = scope !== EVERYWHERE;
  // These two have one place for a model, the chosen one's: another agent or provider has other models.
  const isShared = id.startsWith("key:") || id.startsWith("acp");
  return (
    <>
      <header className="flex items-center gap-3">
        <AgentMark logo={runner.logo} size="lg" />
        <div className="min-w-0 flex-1">
          <p className="truncate text-body font-medium text-ink">{runner.name}</p>
          {runner.says ? <p className="truncate text-caption text-ink-3">{runner.says}</p> : null}
        </div>
        {isChosen ? (
          <Status tone="bg-green" text={isScoped ? `In use for ${scope.name}` : "In use"} />
        ) : (
          <Button onClick={() => onChoose(id)}>{isScoped ? `Use for ${scope.name}` : "Use this account"}</Button>
        )}
      </header>
      {account ? <AccountLogin account={account} /> : <OwnLogin runner={runner} known={known} />}
      <Section title="Model">
        <Card>
          {account ? <AccountModel account={account} /> : null}
          {isShared && known.everywhere !== id ? (
            <Row label="Model" doc="Use this account everywhere to choose its model." />
          ) : (
            <PrimaryChoices id={id} known={known} />
          )}
        </Card>
      </Section>
      {isScoped && isChosen && own ? (
        <Section title={`Only for ${scope.name}`}>
          <Card>
            <ScopedChoices ai={own} agent={account?.agent ?? agentOf(id)} onSave={onSaveOwn} />
          </Card>
        </Section>
      ) : null}
      <Remove runner={runner} account={account} onRemoved={onRemoved} />
    </>
  );
}

/** Which table of an override holds the choices of a runner that isn't an account. */
const agentOf = (id: string) =>
  id.startsWith("key:") ? "nit" : id.startsWith("acp") ? "acp" : id === "codex" ? "codex" : "claude";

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

/** Your own Claude Code or Codex login: nit uses it as it is, so what it lacks is done in a terminal. */
function OwnLogin({ runner, known }: { runner: Runner; known: Known }) {
  const { id } = runner;
  const status = ownStatus(runner, known);
  if (!status) return null;
  const query = id === "claude" ? claudeAuthQuery : codexAuthQuery;
  const fix = fixFor(id, id === "claude" ? known.claude : known.codex);
  return (
    <Section title="Sign-in">
      <Card>
        <Row
          label="Your own login"
          hint={fix ? <span className="whitespace-normal text-orange-ink">{fix}</span> : undefined}
        >
          <Status
            tone={status.tone}
            text={status.text}
            onCheck={() => queryClient.refetchQueries({ queryKey: query.queryKey })}
          />
        </Row>
      </Card>
    </Section>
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

/** How an account signs in: its login and the folder that is in, or its key and the server that is for. */
function AccountLogin({ account }: { account: AccountEntry }) {
  const { name, agent, provider, folder, url, signedInAs } = account;
  const { isKey, now, isOther, canSignIn, state, check } = useAccount(account);
  const login = useSignIn();
  const saving = useWork();
  const error = login.error ?? saving.error;
  if (isKey)
    return (
      <Section title="Sign-in">
        <Card>
          {url ? <Row label="Address" doc={url} /> : null}
          <Row label="API key" doc="In your keychain." wide>
            <SecretField
              saved={provider !== "compatible"}
              label="API key"
              placeholder="Type a new one"
              canRemove={false}
              store={async (key) => {
                keep(await api.saveAccount(name, settingsOf(account), key ?? undefined), name);
                return true;
              }}
            />
          </Row>
        </Card>
      </Section>
    );
  const use = (who: string) =>
    saving.start(async () => keep(await api.saveAccount(name, { ...settingsOf(account), "signed-in-as": who }), name));
  return (
    <Section title="Sign-in">
      <Card>
        <Row label="Signed in as" hint={<LoginHint {...{ error, isOther, signedInAs, who: now?.account }} />}>
          {login.isWorking ? (
            <Waiting onCancel={login.cancel} />
          ) : (
            <>
              <Status {...(state as AccountState)} onCheck={check} />
              {isOther && now?.account ? (
                <Button size="sm" className="ml-2" onClick={() => now.account && use(now.account)}>
                  Use {now.account}
                </Button>
              ) : null}
              {folder && canSignIn ? (
                <Button size="sm" className="ml-2" onClick={() => login.signIn(name, { agent, folder })}>
                  Sign in
                </Button>
              ) : null}
            </>
          )}
        </Row>
        <Row label="Login folder" doc={folder} />
      </Card>
    </Section>
  );
}

function LoginHint({
  error,
  isOther,
  signedInAs,
  who,
}: {
  error: unknown;
  isOther: boolean;
  signedInAs: string | null;
  who: string | null | undefined;
}): ReactNode {
  if (error)
    return (
      <span role="alert" className="whitespace-normal text-red-ink">
        {reasonOf(error)}
      </span>
    );
  if (!isOther) return null;
  return (
    <span className="whitespace-normal text-orange-ink">
      Set up for {signedInAs}, but its folder is signed in as {who}. Reviews with it are off.
    </span>
  );
}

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

/** Takes it out, once pressed again: a login nit made is signed out and its folder deleted. */
function Remove({
  runner,
  account,
  onRemoved,
}: {
  runner: Runner;
  account: AccountEntry | undefined;
  onRemoved: (id: string) => void;
}) {
  const preferences = useService(IPreferencesService);
  const asking = useConfirm({ isBrief: true });
  const removing = useWork();
  const { id, name } = runner;
  const saved = REMOVE[id];
  // Your own login and the agents found here aren't nit's to take out.
  if (!account && !saved) return null;
  const remove = () =>
    removing.start(async () => {
      if (account) keep(await api.saveAccount(account.name, null), account.name);
      else await saved?.(preferences);
      onRemoved(id);
    });
  return (
    <div className="mt-6 flex items-center gap-3">
      <Button
        tone={asking.isAsking ? "secondary" : "ghost"}
        className="-ml-2.5 text-red-ink"
        loading={removing.isSlow}
        onClick={() => asking.press(remove)}
        onBlur={asking.leave}
      >
        <Trash width={14} height={14} />
        {asking.isAsking ? `Remove ${name}?` : "Remove account"}
      </Button>
      {removing.error ? (
        <p role="alert" className="text-caption text-pretty text-red-ink">
          {reasonOf(removing.error)}
        </p>
      ) : null}
    </div>
  );
}
