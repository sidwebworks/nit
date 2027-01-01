import { useQuery } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { AccountAgent, SignIn } from "~/shared/server/nit";
import { aiProvidersQuery } from "~/shared/server/query";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { Disclosure } from "~/ui/marks";
import { Select } from "~/ui/Select";
import { useWork } from "~/ui/use-work";
import { keyOwner } from "../../../engine";
import { FIELD, Segmented } from "../../controls/fields";
import { Example, Row } from "../../controls/layout";
import { keep, useSignIn, Waiting } from "./sign-in";

/** What can be added: a login or key of an agent's, a key alone, or an agent by its command. */
type Kind = AccountAgent | "command";

const KINDS: { value: Kind; label: string }[] = [
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
  { value: "nit", label: "An API key alone" },
  { value: "command", label: "Another agent" },
];

const KIND_DOCS: Record<Kind, string> = {
  claude: "Claude Code, on a login or key of this account's own.",
  codex: "Codex, on a login or key of this account's own.",
  nit: "nit calls the provider itself. There is nothing to install.",
  command: "On its own sign-in. Applying comments still uses Claude Code.",
};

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

/** An account being added: its name, what it runs on, and its login or key. */
export function AddAccount({
  taken,
  onAdded,
  onCancel,
}: {
  taken: string[];
  /** It is there now, as the runner `id`. */
  onAdded: (id: string) => void;
  onCancel: () => void;
}) {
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
  const [isFolderOpen, setFolderOpen] = useState(false);
  const saving = useWork();
  const login = useSignIn();
  const nameField = useRef<HTMLInputElement>(null);
  const nameProblem = useId();
  useEffect(() => nameField.current?.focus(), []);
  const name = typedName.trim();
  const isCommand = agent === "command";
  const isKey = agent === "nit" || (!isCommand && way === "api-key");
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
      return onAdded("acp");
    }
    const id = `account:${name}`;
    if (!isKey) return login.signIn(name, { agent, folder: folder.trim() }, () => onAdded(id));
    const account: Parameters<typeof api.saveAccount>[1] =
      agent === "nit"
        ? { agent, provider: ownApi ?? ("compatible" as const), url, "sign-in": "api-key" as const }
        : { agent, "sign-in": "api-key" as const };
    saving.start(async () => {
      keep(await api.saveAccount(name, account, key.trim() || undefined), name);
      onAdded(id);
    });
  };
  const typeKey = (typed: string) => {
    setKey(typed);
    // A key says whose it is by how it starts.
    const owner = keyOwner(typed);
    if (agent === "nit" && isOwnApi && owner) setProvider(owner);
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
        <Row wide label="Runs on" doc={KIND_DOCS[agent]}>
          <Select label="Runs on" value={agent} options={KINDS} onChange={setAgent} />
        </Row>
        {isCommand ? (
          <Row wide label="Command" doc="What starts it. It speaks the Agent Client Protocol.">
            <input
              aria-label="Command"
              value={command}
              onChange={(e) => setCommand(e.target.value)}
              placeholder="my-agent --acp"
              autoComplete="off"
              spellCheck={false}
              className={`${FIELD} w-full font-mono text-caption`}
            />
          </Row>
        ) : (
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
        )}
        {agent === "claude" || agent === "codex" ? (
          <Row label="Sign in with">
            <Segmented label="Sign in with" value={way} options={SIGN_INS} onChange={setWay} />
          </Row>
        ) : null}
        {agent === "nit" ? (
          <Row wide label="Provider">
            <Select
              label="Provider"
              value={provider}
              options={[
                { value: "anthropic", label: "Anthropic" },
                { value: "openai", label: "OpenAI" },
                ...presets.map((p) => ({ value: p.id, label: p.name })),
                { value: OTHER_SERVER, label: "Another server" },
              ]}
              onChange={setProvider}
            />
          </Row>
        ) : null}
        {agent === "nit" && provider === OTHER_SERVER ? (
          <Row wide label="Address" doc="Any server that speaks OpenAI's chat API, up to its version.">
            <input
              aria-label="Address"
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              placeholder="http://localhost:11434/v1"
              autoComplete="off"
              spellCheck={false}
              className={`${FIELD} w-full font-mono text-caption`}
            />
          </Row>
        ) : null}
        {isKey ? (
          <Row
            wide
            label="API key"
            doc={`Kept in your keychain, never in config.toml.${isKeyOptional ? " Only if the server wants one." : ""}`}
          >
            <input
              type="password"
              aria-label="API key"
              value={key}
              onChange={(e) => typeKey(e.target.value)}
              placeholder={isKeyOptional ? "Its API key" : example.key}
              autoComplete="off"
              spellCheck={false}
              className={`${FIELD} w-full font-mono text-caption`}
            />
          </Row>
        ) : isCommand ? null : (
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
                placeholder={example.folder}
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
              <Button onClick={onCancel}>Cancel</Button>
              <Button type="submit" tone="primary" loading={saving.isSlow} disabled={!isReady}>
                {isKey || isCommand ? "Add account" : `Sign in with ${agent === "codex" ? "Codex" : "Claude Code"}`}
              </Button>
            </>
          )}
        </div>
      </Example>
    </form>
  );
}
