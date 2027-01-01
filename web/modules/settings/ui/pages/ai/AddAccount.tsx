import { Toggle } from "@base-ui/react/toggle";
import { ToggleGroup } from "@base-ui/react/toggle-group";
import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useId, useState } from "react";
import { AgentLogo, AgentMark } from "~/modules/ai/ui/AgentLogo";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountAgent, SignIn } from "~/shared/server/nit";
import { aiProvidersQuery } from "~/shared/server/query";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { Key } from "~/ui/icons";
import { Disclosure } from "~/ui/marks";
import { Select } from "~/ui/Select";
import { SidePanel, SidePanelBody } from "~/ui/SidePanel";
import { useWork } from "~/ui/use-work";
import { keyOwner } from "../../../engine";
import { FIELD, Segmented } from "../../controls/fields";
import { keep, useSignIn, Waiting } from "./sign-in";

/** What can be added: a login or key of an agent's, a key alone, or an agent by its command. */
type Kind = AccountAgent | "command";

/** `logo` null is a key's own icon. */
const KINDS: { value: Kind; label: string; says: string; logo: string | null }[] = [
  { value: "claude", label: "Claude Code", says: "Another login", logo: "claude" },
  { value: "codex", label: "Codex", says: "Another login", logo: "codex" },
  { value: "nit", label: "API key", says: "Nothing to install", logo: null },
  { value: "command", label: "Other agent", says: "By its command", logo: "" },
];

const SIGN_INS = [
  { value: "account", label: "Browser login" },
  { value: "api-key", label: "API key" },
] as const;

/** What each agent's fields take, by example. */
const EXAMPLES = {
  claude: { key: "sk-ant-…", folder: "~/.claude-work" },
  codex: { key: "sk-…", folder: "~/.codex-work" },
};

const OTHER_SERVER = "other-server";
const NOT_PRESETS = new Set(["anthropic", "openai", "compatible", OTHER_SERVER]);

/** The servers the models.dev catalog has an address for: OpenRouter and the like. */
function usePresets() {
  const answer = useQuery(aiProvidersQuery).data;
  const listed = answer && "providers" in answer ? answer.providers : [];
  return listed.filter((p) => !NOT_PRESETS.has(p.id));
}

type Props = {
  taken: string[];
  /** It is there now, as the runner `id`. */
  onAdded: (id: string, needsModel: boolean) => void;
  onClose: () => void;
};

/** Adds an account, in a drawer as its settings are. */
export function AddAccount({ open, ...form }: Props & { open: boolean }) {
  return (
    <SidePanel
      open={open}
      onOpenChange={(isOpen) => !isOpen && form.onClose()}
      title="Add account"
      width="w-[480px]"
      staysOpen
    >
      <SidePanelBody className="px-5 pt-5 pb-6">
        <AddForm {...form} />
      </SidePanelBody>
    </SidePanel>
  );
}

/** What it runs on, each with its logo: the first thing to say, as the rest follows from it. */
function Kinds({ kind, onChange }: { kind: Kind; onChange: (kind: Kind) => void }) {
  return (
    <ToggleGroup
      aria-label="Runs on"
      value={[kind]}
      onValueChange={(next) => next[0] && onChange(next[0] as Kind)}
      className="grid grid-cols-2 gap-2"
    >
      {KINDS.map((k) => (
        <Toggle
          key={k.value}
          value={k.value}
          aria-label={k.label}
          className="flex items-center gap-3 rounded-card bg-surface p-2.5 text-left outline-none inset-ring inset-ring-line-soft transition duration-150 ease-out hover:inset-ring-line focus-visible:shadow-focus-field data-pressed:bg-accent-tint data-pressed:inset-ring-accent-solid"
        >
          {k.logo === null ? (
            <span className="flex size-8 shrink-0 items-center justify-center rounded-control bg-inset text-ink">
              <Key aria-hidden width={16} height={16} />
            </span>
          ) : (
            <AgentMark logo={k.logo} />
          )}
          <span className="flex min-w-0 flex-col">
            <span className="truncate text-body font-medium text-ink">{k.label}</span>
            <span className="truncate text-caption text-ink-3">{k.says}</span>
          </span>
        </Toggle>
      ))}
    </ToggleGroup>
  );
}

/** A field under its name, with a line under it where it needs one. */
const Labelled = ({ name, doc, children }: { name: string; doc?: ReactNode; children: ReactNode }) => (
  <div className="flex flex-col gap-1.5">
    <span className="text-caption font-medium text-ink-2">{name}</span>
    {children}
    {doc ? <span className="text-caption text-pretty text-ink-3">{doc}</span> : null}
  </div>
);

/** What it runs on and its name, then its login or key. What few need is under More options. */
function AddForm({ taken, onAdded, onClose }: Props) {
  const preferences = useService(IPreferencesService);
  const [typedName, setName] = useState("");
  const [agent, setAgent] = useState<Kind>("claude");
  const [way, setWay] = useState<SignIn>("account");
  const [key, setKey] = useState("");
  const [folder, setFolder] = useState("");
  const [provider, setProvider] = useState("anthropic");
  const [address, setAddress] = useState("");
  const [command, setCommand] = useState("");
  const presets = usePresets();
  const [isMoreOpen, setMoreOpen] = useState(false);
  const saving = useWork();
  const login = useSignIn();
  const nameProblem = useId();
  const isAgent = agent === "claude" || agent === "codex";
  const name = typedName.trim();
  const isCommand = agent === "command";
  const isKey = agent === "nit" || (isAgent && way === "api-key");
  // OpenRouter and the like are a server whose address nit knows.
  const ownApi = provider === "anthropic" || provider === "openai" ? provider : null;
  const isOwnApi = ownApi !== null;
  const url = isOwnApi ? "" : (presets.find((p) => p.id === provider)?.api ?? address.trim());
  const example = EXAMPLES[agent === "codex" || (agent === "nit" && provider === "openai") ? "codex" : "claude"];
  // A server of your own may want no key.
  const isKeyOptional = agent === "nit" && !isOwnApi;
  const problem = taken.includes(name)
    ? `There is an account named ${name} already.`
    : name && !/^[A-Za-z0-9_-]+$/.test(name)
      ? "Use letters, digits, - and _."
      : null;
  const error = saving.error ?? login.error;
  const isReady = isCommand
    ? !!command.trim()
    : !!name &&
      !problem &&
      (!isKey || isKeyOptional || !!key.trim()) &&
      (agent !== "nit" || isOwnApi || /^https?:\/\/\S+$/.test(url));
  const add = () => {
    saving.clear();
    login.clear();
    if (isCommand) {
      preferences.updatePreferences({ acpCommand: command.trim() });
      return onAdded("acp", false);
    }
    const id = `account:${name}`;
    if (!isKey) return login.signIn(name, { agent, folder: folder.trim() }, () => onAdded(id, false));
    const account: Parameters<typeof api.saveAccount>[1] =
      agent === "nit"
        ? { agent, provider: ownApi ?? ("compatible" as const), url, "sign-in": "api-key" as const }
        : { agent, "sign-in": "api-key" as const };
    saving.start(async () => {
      keep(await api.saveAccount(name, account, key.trim() || undefined), name);
      // Only Anthropic has a default nit knows.
      onAdded(id, agent === "nit" && ownApi !== "anthropic");
    });
  };
  const typeKey = (typed: string) => {
    setKey(typed);
    // A key says whose it is by how it starts.
    const owner = keyOwner(typed);
    if (agent === "nit" && isOwnApi && owner) setProvider(owner);
  };
  const keyField = (
    <Labelled
      name="Key"
      doc={isKeyOptional ? "Kept in your keychain. Leave empty if the server needs none." : "Kept in your keychain."}
    >
      <input
        type="password"
        aria-label="API key"
        value={key}
        onChange={(e) => typeKey(e.target.value)}
        placeholder={isKeyOptional ? "" : example.key}
        autoComplete="off"
        spellCheck={false}
        className={`${FIELD} font-mono text-caption`}
      />
    </Labelled>
  );
  return (
    <form
      aria-label="Add account"
      onSubmit={(e) => {
        e.preventDefault();
        if (isReady && !saving.isBusy() && !login.isBusy()) add();
      }}
    >
      <fieldset disabled={saving.isWorking || login.isWorking} className="flex min-w-0 flex-col gap-4">
        <Kinds kind={agent} onChange={setAgent} />
        {isCommand ? (
          <Labelled name="Command" doc="Starts an agent that speaks ACP. Applying comments still uses Claude Code.">
            <input
              aria-label="Command"
              value={command}
              onChange={(e) => setCommand(e.target.value)}
              placeholder="my-agent --acp"
              autoComplete="off"
              spellCheck={false}
              className={`${FIELD} font-mono text-caption`}
            />
          </Labelled>
        ) : (
          <Labelled
            name="Name"
            doc={
              problem ? (
                <span id={nameProblem} role="alert" className="text-red-ink">
                  {problem}
                </span>
              ) : null
            }
          >
            <input
              data-first-focus
              aria-label="Account name"
              aria-invalid={!!problem}
              aria-describedby={problem ? nameProblem : undefined}
              value={typedName}
              onChange={(e) => setName(e.target.value)}
              placeholder="work"
              autoComplete="off"
              spellCheck={false}
              className={FIELD}
            />
          </Labelled>
        )}
        {agent === "nit" ? (
          <>
            <Labelled name="Provider">
              <Select
                label="Provider"
                value={provider}
                options={[
                  { value: "anthropic", label: "Anthropic", icon: <AgentLogo logo="anthropic" size={14} /> },
                  { value: "openai", label: "OpenAI", icon: <AgentLogo logo="openai" size={14} /> },
                  ...presets.map((p) => ({ value: p.id, label: p.name, icon: <AgentLogo logo={p.id} size={14} /> })),
                  { value: OTHER_SERVER, label: "Another server" },
                ]}
                onChange={setProvider}
              />
            </Labelled>
            {provider === OTHER_SERVER ? (
              <Labelled name="Address" doc="A server that speaks OpenAI's chat API.">
                <input
                  aria-label="Address"
                  value={address}
                  onChange={(e) => setAddress(e.target.value)}
                  placeholder="http://localhost:11434/v1"
                  autoComplete="off"
                  spellCheck={false}
                  className={`${FIELD} font-mono text-caption`}
                />
              </Labelled>
            ) : null}
            {keyField}
          </>
        ) : null}
        {isAgent ? (
          <>
            <button
              type="button"
              aria-expanded={isMoreOpen}
              onClick={() => {
                // Closed, it is a browser login in nit's own folder again: what is out of sight is never sent.
                setFolder("");
                setWay("account");
                setMoreOpen(!isMoreOpen);
              }}
              className="flex items-center gap-1 self-start rounded-chip text-caption font-medium text-ink-3 outline-none hover:text-ink focus-visible:shadow-focus-field"
            >
              <Disclosure open={isMoreOpen} />
              More options
            </button>
            {isMoreOpen ? (
              <>
                <Labelled name="Sign in with">
                  <Segmented label="Sign in with" value={way} options={SIGN_INS} onChange={setWay} />
                </Labelled>
                {isKey ? (
                  keyField
                ) : (
                  <Labelled name="Login folder" doc="Only if you have one already. Else nit makes one.">
                    <input
                      aria-label="Login folder"
                      value={folder}
                      onChange={(e) => setFolder(e.target.value)}
                      placeholder={example.folder}
                      autoComplete="off"
                      spellCheck={false}
                      className={`${FIELD} font-mono text-caption`}
                    />
                  </Labelled>
                )}
              </>
            ) : null}
          </>
        ) : null}
      </fieldset>
      {error ? (
        <p role="alert" className="mt-4 text-caption text-pretty text-red-ink">
          {reasonOf(error)}
        </p>
      ) : null}
      <div className="mt-5 flex items-center justify-end gap-2">
        {login.isWorking ? (
          <Waiting onCancel={login.cancel} />
        ) : (
          <>
            <Button onClick={onClose}>Cancel</Button>
            <Button type="submit" tone="primary" loading={saving.isSlow} disabled={!isReady}>
              {isKey || isCommand ? "Add account" : `Sign in with ${agent === "codex" ? "Codex" : "Claude Code"}`}
            </Button>
          </>
        )}
      </div>
    </form>
  );
}
