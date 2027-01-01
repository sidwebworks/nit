import { useQuery } from "@tanstack/react-query";
import { ILicenseService } from "~/modules/ai/license-service";
import { ProChip } from "~/modules/ai/ui/CoReviewButton";
import { Locked } from "~/shared/server/answers";
import { agentChoicesQuery, modelsQuery } from "~/shared/server/query";
import type { KeyProvider } from "~/shared/server/wire";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService, useServices } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Select } from "~/ui/Select";
import type { Def } from "../../../settings-defs";
import { Status } from "../../controls/CheckAgain";
import { Row } from "../../controls/layout";
import { Setting } from "../../controls/Setting";

type ModelSource = KeyProvider | "claude" | "codex";

const SOURCE_NAME: Record<ModelSource, string> = {
  anthropic: "Anthropic",
  openai: "OpenAI",
  compatible: "the server",
  claude: "Claude Code",
  codex: "Codex",
};

/**
 * The model, picked from what its source offers now: a provider's own list on the key saved for
 * it, the agent's, or the models.dev catalog when the source can't list its own. nit keeps no list
 * of its own, so a model that came out yesterday is there and one that was retired is not. The
 * saved choice stays in the list when the source no longer names it. While the source can't be
 * asked (nothing saved to ask with, the agent not installed, no answer) the model is a name to
 * type, and the row above it says why. Anthropic and OpenAI still ask without a key, for the
 * catalog's list.
 */
export function ModelRow({
  source,
  def,
  ready,
  asked,
  account,
}: {
  source: ModelSource;
  /** Asks on this account's own key. */
  account?: string | undefined;
  def: Def;
  /** There is something to ask the source with: its key saved, the agent installed. */
  ready: boolean;
  /** What that is, in a word: when it changes the source is asked again. */
  asked: string;
}) {
  const services = useServices();
  const value = String(useStore(def.get));
  const canAsk = ready || source === "anthropic" || source === "openai";
  const q = useQuery({ ...modelsQuery(source, asked, account), enabled: canAsk });
  const from = SOURCE_NAME[source];
  if (!canAsk) return <Setting def={def} />;
  if (q.isPending)
    return (
      <Row label={def.label} find={def.find}>
        <Status tone="bg-ink-3" text={`Asking ${from}…`} />
      </Row>
    );
  if (q.error instanceof Locked) return <LockedRow label={def.label} find={def.find} said={q.error.message} />;
  const failed = q.data && "error" in q.data ? q.data.error : undefined;
  const error = failed ?? (q.isError ? `nit couldn't ask ${from} for its models.` : undefined);
  const answer = q.data && "models" in q.data ? q.data : undefined;
  const listed = answer?.models ?? [];
  const fromCatalog = answer?.origin === "models.dev";
  if (error || !listed.length)
    return (
      <>
        <Row label="Models" find="model list" error={error}>
          <Status
            tone="bg-orange"
            text={error ? "Couldn't list them" : `${from} listed none`}
            onCheck={() => void q.refetch()}
          />
        </Row>
        <Setting def={def} />
      </>
    );
  // The default leaves the choice to the source: empty for a provider, `default` for Claude Code.
  const own = String(def.default);
  // Only Anthropic's API has a default nit knows: on another, nothing runs until one is picked.
  const isNeeded = source === "openai" || source === "compatible";
  const options = [
    { value: own, label: isNeeded ? "Choose a model" : "Default" },
    ...listed.filter((m) => m.id !== own && m.id !== "default").map((m) => ({ value: m.id, label: m.name })),
    // Picked before, and no longer listed: still what is chosen.
    ...(value !== own && !listed.some((m) => m.id === value) ? [{ value, label: value }] : []),
  ];
  return (
    <Row
      label={def.label}
      doc={fromCatalog ? "From the models.dev catalog." : undefined}
      find={def.find}
      configKey={def.configKey}
      changed={value !== own}
      onReset={() => def.set(def.default, services)}
    >
      <Select label={def.label} value={value} options={options} onChange={(v: string) => def.set(v, services)} />
    </Row>
  );
}

/**
 * Community: asking an agent or a provider starts it, which is AI. The way to nit Pro, as other AI
 * features give.
 */
function LockedRow({ label, find, said }: { label: string; find?: string | undefined; said: string }) {
  const license = useService(ILicenseService);
  return (
    <Row label={label} find={find} doc={said}>
      <span className="flex min-w-0 items-center gap-2">
        <ProChip />
        <Button tone="ghost" className="-mr-1.5" onClick={() => license.openProSettings()}>
          nit Pro
        </Button>
      </span>
    </Row>
  );
}

/**
 * The value that leaves a choice at the agent's own. Not a word an agent could list: OpenCode
 * has an effort it calls `default`.
 */
const OWN = "\u0000own";

/**
 * The model and the effort of an agent reached over ACP, from what the agent itself offers: it
 * is asked when this shows. Each stays the agent's own until one is picked.
 */
export function AgentChoices({ agent, command }: { agent: string; command: string }) {
  const p = useStore((s) => s.prefs);
  const preferences = useService(IPreferencesService);
  const q = useQuery(agentChoicesQuery(agent, command));
  const ask = () => void q.refetch();
  if (q.isPending)
    return (
      <Row label="Model" find="effort thinking reasoning">
        <Status tone="bg-ink-3" text="Asking the agent…" />
      </Row>
    );
  if (q.error instanceof Locked)
    return <LockedRow label="Model" find="effort thinking reasoning" said={q.error.message} />;
  const answered = q.data && "choices" in q.data ? q.data.choices : [];
  const failed = q.data && "error" in q.data ? q.data.error : undefined;
  const error = failed ?? (q.isError ? "nit couldn't ask the agent." : undefined);
  if (error)
    return (
      // The agent's own words can be long: whole behind the mark, not cut off on the row.
      <Row label="Model" find="effort thinking reasoning" error={error}>
        <Status tone="bg-orange" text="Couldn't ask the agent" onCheck={ask} />
      </Row>
    );
  const rows = (
    [
      ["Model", "model", "acpModel", "model"],
      ["Effort", "thought_level", "acpEffort", "thinking reasoning effort"],
    ] as const
  ).flatMap(([label, category, pref, find]) => {
    const choice = answered.find((c) => c.category === category);
    return choice ? [{ label, pref, find, choice }] : [];
  });
  if (!rows.length)
    return (
      <Row label="Model" find="effort thinking reasoning" doc="This agent offers no choice of model or effort.">
        <Status tone="bg-ink-3" text="The agent's own" onCheck={ask} />
      </Row>
    );
  return rows.map(({ label, pref, find, choice }) => {
    const chosen = p[pref];
    const own = choice.values.find((v) => v.value === choice.current)?.name;
    // An agent's own "Default" is the same as leaving it alone: said once, not twice.
    const isDefault = (name: string) => name.trim().toLowerCase() === "default";
    const options = [
      { value: OWN, label: own && !isDefault(own) ? `Default · ${own}` : "Default" },
      ...choice.values
        .filter((v) => !(v.value === choice.current && isDefault(v.name)))
        .map((v) => ({ value: v.value, label: v.name })),
      // One chosen before that the agent no longer lists is still shown: a pass will say so.
      ...(chosen && !choice.values.some((v) => v.value === chosen) ? [{ value: chosen, label: chosen }] : []),
    ];
    const set = (v: string) => preferences.updatePreferences({ [pref]: v === OWN ? "" : v });
    return (
      <Row key={pref} label={label} find={find} changed={!!chosen} onReset={() => set(OWN)}>
        <Select label={label} value={chosen || OWN} options={options} onChange={set} />
      </Row>
    );
  });
}
