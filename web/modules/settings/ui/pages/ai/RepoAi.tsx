import { useQuery } from "@tanstack/react-query";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { RepoAi, RepoAiNow } from "~/shared/server/nit";
import {
  accountsQuery,
  agentsQuery,
  launchpadQuery,
  queryClient,
  repoAiNowQuery,
  repoAiQuery,
} from "~/shared/server/query";
import type { Reviewer } from "~/shared/server/wire";
import { type Option, Select } from "~/ui/Select";
import { useWork } from "~/ui/use-work";
import { EVERYWHERE, reviewOf, scopesOf, typedScope, widerScope } from "../../../ai-scopes";
import { SETTINGS } from "../../../settings-defs";
import { Status, Unread } from "../../controls/CheckAgain";
import { TextField } from "../../controls/fields";
import { Card, Pending, Row } from "../../controls/layout";
import { agentName } from "./Accounts";
import { ScopeSelect } from "./ScopeSelect";

/** The saved scopes and the ones your reviews could be given, with those reviews. */
function useScopes() {
  const reviews = useQuery(launchpadQuery).data?.reviews ?? [];
  const saved = (useQuery(repoAiQuery).data?.repos ?? []).map((entry) => entry.key);
  return { reviews, scopes: scopesOf(saved, reviews) };
}

/** The picker of whose choices show: `of` is a scope's key, or empty for everywhere. */
export function ScopePicker({ of, onPick }: { of: string; onPick: (key: string) => void }) {
  const { scopes } = useScopes();
  const shown = of ? (scopes.find((s) => s.key === of) ?? typedScope(of) ?? EVERYWHERE) : EVERYWHERE;
  return (
    <ScopeSelect
      shown={shown}
      scopes={scopes.includes(shown) || shown === EVERYWHERE ? scopes : [shown, ...scopes]}
      onChange={onPick}
    />
  );
}

const SAME = "same";
const ACCOUNT = "account:";
type Agent = "claude" | "codex" | "nit" | "acp";

/** What an agent takes for one repository: a name to type, or one of its setting's choices. */
const FIELDS: Record<Agent, { key: string; label: string; options?: readonly Option[]; placeholder?: string }[]> = {
  claude: [
    { key: "model", label: "Model" },
    { key: "effort", label: "Effort", options: choicesOf("effort") },
  ],
  codex: [
    { key: "model", label: "Model" },
    { key: "effort", label: "Reasoning", options: choicesOf("codexEffort") },
  ],
  nit: [
    {
      key: "provider",
      label: "Provider",
      options: [
        { value: "anthropic", label: "Anthropic" },
        { value: "openai", label: "OpenAI" },
        { value: "compatible", label: "Another server" },
      ],
    },
    { key: "url", label: "Model server", placeholder: "http://localhost:11434/v1" },
    { key: "model", label: "Model" },
    { key: "effort", label: "Effort", options: choicesOf("nitEffort") },
  ],
  acp: [
    { key: "command", label: "Command", placeholder: "my-agent --acp" },
    { key: "model", label: "Model" },
    { key: "effort", label: "Effort" },
  ],
};

function choicesOf(name: "effort" | "codexEffort" | "nitEffort"): readonly Option[] {
  const { control } = SETTINGS[name];
  return control?.type === "select" ? control.options : [];
}

const NONE: RepoAi = { reviewer: null, claude: null, codex: null, nit: null, acp: null, account: null };

const WAYS: Record<string, string> = { nit: "An API key", claude: "Claude Code", codex: "Codex", acp: "Another agent" };

/** One repository's, organization's or folder's AI choices, saved as each is made. */
export function ScopedAi({ of }: { of: string }) {
  const { scopes, reviews } = useScopes();
  const wider = widerScope(of, scopes, reviews);
  const now = useQuery(repoAiNowQuery(reviewOf(of, reviews))).data;
  const listQ = useQuery(repoAiQuery);
  const accounts = useQuery(accountsQuery).data?.accounts ?? [];
  const found = useQuery(agentsQuery).data ?? [];
  const saving = useWork();
  if (listQ.error) return <Unread label={of} find="repository ai override" onCheck={() => void listQ.refetch()} />;
  if (!listQ.data) return <Pending labels={["Run AI with", "Model"]} />;
  const ai = listQ.data.repos.find((entry) => entry.key.toLowerCase() === of.toLowerCase())?.ai ?? NONE;
  const save = (next: RepoAi) =>
    saving.start(async () => {
      queryClient.setQueryData(repoAiQuery.queryKey, await api.saveRepoAi(of, next));
      // Not waited for: it asks the agent who it is, and a choice made meanwhile would be dropped.
      void queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey });
    });

  const account = accounts.find((a) => a.name === ai.account);
  const reviewer = ai.reviewer === "auto" ? null : ai.reviewer;
  const agent: Agent | null = account?.agent ?? reviewer;
  const value = ai.account
    ? ACCOUNT + ai.account
    : ai.reviewer === "acp" && ai.acp?.agent
      ? `acp:${ai.acp.agent}`
      : (reviewer ?? SAME);
  const options: Option[] = [
    { value: SAME, label: `Same as ${wider?.name ?? "everywhere"}` },
    ...accounts.map((a) => ({ value: ACCOUNT + a.name, label: `${a.name} · ${agentName(a.agent)}` })),
    { value: "claude", label: "Claude Code" },
    { value: "codex", label: "Codex" },
    { value: "nit", label: "API key" },
    ...found.map((a) => ({ value: `acp:${a.id}`, label: a.name })),
    { value: "acp", label: "Another agent, by its command" },
  ];
  // What is saved but not on this machine, or no longer in [accounts], is still what is chosen.
  if (!options.some((o) => o.value === value)) options.push({ value, label: value.replace(/^\w+:/, "") });
  const pick = (next: string) => {
    if (next === SAME) return save(NONE);
    if (next.startsWith(ACCOUNT)) return save({ ...NONE, account: next.slice(ACCOUNT.length) });
    const [way, id] = next.split(":") as [Reviewer, string | undefined];
    save({ ...NONE, reviewer: way, ...(id ? { acp: { agent: id, command: null, model: null, effort: null } } : {}) });
  };
  // Every field of the agent's, so the ones not set are there to be written.
  const table = agent ? ((ai[agent] ?? {}) as Record<string, string | null>) : {};
  const set = (key: string, next: string | null) =>
    agent && save({ ...ai, [agent]: { ...table, [key]: next || null } });
  const fields = agent ? FIELDS[agent] : [];
  return (
    <Card>
      <Row
        label="Run AI with"
        doc={
          wider && value !== SAME
            ? `Goes over the choices of ${wider.name}.`
            : "The narrowest choice wins: the repository's, then its folder's, then its organization's."
        }
        find="reviewer account repository organization folder override"
        changed={value !== SAME}
        onReset={() => save(NONE)}
        hint={
          saving.error ? (
            <span role="alert" className="whitespace-normal text-red">
              {reasonOf(saving.error)}
            </span>
          ) : undefined
        }
      >
        <Select label="Run AI with" value={value} options={options} onChange={pick} />
      </Row>
      {fields
        .filter(
          (f) => (f.key !== "url" || ai.nit?.provider === "compatible") && (f.key !== "command" || !ai.acp?.agent),
        )
        .map((f) => (
          <Row
            key={`${of}:${f.key}`}
            label={f.label}
            find="model effort override"
            wide={!f.options}
            changed={!!table[f.key]}
            onReset={() => set(f.key, null)}
          >
            {f.options ? (
              <Select
                label={f.label}
                value={table[f.key] ?? SAME}
                options={[{ value: SAME, label: "Same as everywhere" }, ...f.options]}
                onChange={(next) => set(f.key, next === SAME ? null : next)}
              />
            ) : (
              <TextField
                key={saving.failures}
                label={f.label}
                value={table[f.key] ?? ""}
                placeholder={f.placeholder ?? "Same as everywhere"}
                onSave={(next) => set(f.key, next)}
                mono
              />
            )}
          </Row>
        ))}
      {now ? <RunsOn now={now} /> : null}
    </Card>
  );
}

/** What the repository's reviews run on, all its choices taken together, or why nothing can. */
function RunsOn({ now: { effective } }: { now: RepoAiNow }) {
  return (
    <Row label="Reviews run on" hint={effective.runs ? undefined : effective.why} find="effective ai runs">
      <Status
        tone={effective.runs ? "bg-green" : "bg-orange"}
        text={effective.runs ? (WAYS[effective.runs] ?? effective.runs) : "Nothing"}
      />
    </Row>
  );
}

/** Says, under everywhere's choices, which scopes don't follow them. */
export function Overrides({ onPick }: { onPick: (key: string) => void }) {
  const repos = useQuery(repoAiQuery).data?.repos ?? [];
  if (!repos.length) return null;
  return (
    <Row label="Overrides" find="override repository organization folder" wide>
      <div className="flex flex-wrap justify-end gap-1">
        {repos.map((entry) => (
          <button
            key={entry.key}
            type="button"
            onClick={() => onPick(entry.key)}
            className="min-w-0 truncate rounded-chip bg-inset px-1.5 font-mono text-micro leading-5 text-ink-2 hover:text-ink"
          >
            {entry.key}
          </button>
        ))}
      </div>
    </Row>
  );
}
