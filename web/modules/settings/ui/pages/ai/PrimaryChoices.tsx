import { type ReactNode, use } from "react";
import type { useRunners } from "~/modules/ai/ui/use-runners";
import type { RepoAi } from "~/shared/server/nit";
import { useStore } from "~/shared/state/state";
import type { Option } from "~/ui/Select";
import { Select } from "~/ui/Select";
import { SETTINGS } from "../../../settings-defs";
import { TextField } from "../../controls/fields";
import { Find, Row } from "../../controls/layout";
import { Setting } from "../../controls/Setting";
import { AgentChoices, ModelRow } from "./Model";

/** Rows that belong to the account above them. */
export const Under = ({ children }: { children: ReactNode }) => (
  <div className={`divide-y divide-line-soft ${use(Find) ? "" : "pl-5"}`}>{children}</div>
);

type Known = ReturnType<typeof useRunners>;

/** The model and effort of what runs everywhere. An account's model is its own, on its row. */
export function PrimaryChoices({ id, known }: { id: string; known: Known }) {
  const p = useStore((s) => s.prefs);
  const { claude, codex, accounts } = known;
  const [kind, rest] = id.split(/:(.*)/);
  const agent = kind === "account" ? accounts.find((a) => a.name === rest)?.agent : kind;
  if (kind === "acp") return <AgentChoices agent={p.acpAgent} command={p.acpCommand.trim()} />;
  if (agent === "claude")
    return (
      <>
        {kind === "account" ? null : (
          <ModelRow source="claude" def={SETTINGS.model} ready={!!claude?.installed} asked={claude?.method ?? ""} />
        )}
        <Setting def={SETTINGS.effort} />
      </>
    );
  if (agent === "codex")
    return (
      <>
        {kind === "account" ? null : (
          <ModelRow source="codex" def={SETTINGS.codexModel} ready={!!codex?.installed} asked={codex?.method ?? ""} />
        )}
        <Setting def={SETTINGS.codexEffort} />
      </>
    );
  return (
    <>
      {kind === "key" ? (
        <ModelRow
          source={rest === "openai" || rest === "compatible" ? rest : "anthropic"}
          def={SETTINGS.nitModel}
          ready
          asked={rest === "compatible" ? p.nitUrl.trim() : "key"}
        />
      ) : null}
      <Setting def={SETTINGS.nitEffort} />
    </>
  );
}

const SAME = "same";

/** The model and effort one scope's own primary runs with, where they differ from everywhere's. */
export function ScopedChoices({
  ai,
  agent,
  onSave,
}: {
  ai: RepoAi;
  /** Which of the override's tables the choices are in. */
  agent: "claude" | "codex" | "nit" | "acp";
  onSave: (ai: RepoAi) => void;
}) {
  const table = (ai[agent] ?? {}) as { model?: string | null; effort?: string | null };
  const set = (key: "model" | "effort", next: string | null) =>
    onSave({ ...ai, [agent]: { ...table, [key]: next || null } });
  const efforts = effortsOf(agent);
  return (
    <>
      {/* An account has its model on its own row: here only when config.toml sets another for the scope. */}
      {!ai.account || table.model ? (
        <Row label="Model" find="model override" wide changed={!!table.model} onReset={() => set("model", null)}>
          <TextField
            label="Model"
            value={table.model ?? ""}
            placeholder="Same as everywhere"
            onSave={(next) => set("model", next)}
            mono
          />
        </Row>
      ) : null}
      {efforts.length ? (
        <Row
          label="Effort"
          find="effort reasoning override"
          changed={!!table.effort}
          onReset={() => set("effort", null)}
        >
          <Select
            label="Effort"
            value={table.effort ?? SAME}
            options={[{ value: SAME, label: "Same as everywhere" }, ...efforts]}
            onChange={(next: string) => set("effort", next === SAME ? null : next)}
          />
        </Row>
      ) : null}
    </>
  );
}

function effortsOf(agent: "claude" | "codex" | "nit" | "acp"): readonly Option[] {
  if (agent === "acp") return [];
  const { control } = { claude: SETTINGS.effort, codex: SETTINGS.codexEffort, nit: SETTINGS.nitEffort }[agent];
  return control.type === "select" ? control.options : [];
}
