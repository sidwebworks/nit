import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { ClaudeEffort, CodexEffort, Provider, RepoAi, RepoAiEntry, RepoAiNow, SignIn } from "~/shared/server/nit";
import { claudeAuthQuery, codexAuthQuery, queryClient, repoAiNowQuery, repoAiQuery } from "~/shared/server/query";
import type { AiRuns, AuthStatus, Reviewer } from "~/shared/server/wire";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { Field } from "~/ui/Field";
import { type Option, Select } from "~/ui/Select";
import { SETTINGS } from "../../../settings-defs";
import { Status, Unread } from "../../controls/CheckAgain";
import { Segmented } from "../../controls/fields";
import { Card, Pending, Row, Section, useSettingsRepo } from "../../controls/layout";

/**
 * AI choices that beat the global [`ai`] table for one repository, organization or folder, under
 * `[repo."…".ai]`. A row is one override; "This review" names the override in effect for the open
 * review, with a shortcut that starts an override for its repository, organization or folder.
 */

/** What is written to clear an override: an empty `RepoAi` removes the `[repo."…".ai]` table. */
const EMPTY: RepoAi = { reviewer: null, claude: null, codex: null, nit: null, acp: null, account: null };

const REVIEWER_LABEL: Record<Reviewer, string> = {
  auto: "Default",
  nit: "API key",
  claude: "Claude Code",
  codex: "Codex",
  acp: "Another agent",
};

/** The reviewer, as a segmented row: the same choices as Settings → AI, labelled short enough to sit side by side. */
const REVIEWERS: Option[] = [
  { value: "auto", label: "Default" },
  { value: "nit", label: "API key" },
  { value: "claude", label: "Claude" },
  { value: "codex", label: "Codex" },
  { value: "acp", label: "Agent" },
];

/** "Not set" leaves the field to the global [`ai`] table; a set value beats it. */
const SIGNS: Option[] = [
  { value: "", label: "Not set" },
  { value: "account", label: "Account" },
  { value: "api-key", label: "API key" },
];
const PROVIDERS: Option[] = [
  { value: "", label: "Not set" },
  { value: "auto", label: "Auto" },
  { value: "anthropic", label: "Anthropic" },
  { value: "openai", label: "OpenAI" },
  { value: "compatible", label: "Another server" },
];
const EFFORTS: Option[] = [
  { value: "", label: "Not set" },
  { value: "default", label: "Default" },
  { value: "low", label: "Low" },
  { value: "medium", label: "Medium" },
  { value: "high", label: "High" },
  { value: "xhigh", label: "Extra high" },
  { value: "max", label: "Max" },
];
/** Codex has no "max". */
const CODEX_EFFORTS = EFFORTS.filter((e) => e.value !== "max");

type ClaudeDraft = { "sign-in": SignIn | null; model: string; effort: ClaudeEffort | null };
type CodexDraft = { "sign-in": SignIn | null; model: string; effort: CodexEffort | null };
type NitDraft = { provider: Provider | null; model: string; url: string; effort: ClaudeEffort | null };
type AcpDraft = { agent: string; command: string; model: string; effort: string };

/** The editor's working copy: empty strings and null stand for "not set", written as null. */
type Draft = { reviewer: Reviewer; claude: ClaudeDraft; codex: CodexDraft; nit: NitDraft; acp: AcpDraft };

const NO_CLAUDE: ClaudeDraft = { "sign-in": null, model: "", effort: null };
const NO_CODEX: CodexDraft = { "sign-in": null, model: "", effort: null };
const NO_NIT: NitDraft = { provider: null, model: "", url: "", effort: null };
const NO_ACP: AcpDraft = { agent: "", command: "", model: "", effort: "" };

const draftOf = (ai: RepoAi | null): Draft => ({
  reviewer: ai?.reviewer ?? "auto",
  claude: ai?.claude
    ? { "sign-in": ai.claude["sign-in"], model: ai.claude.model ?? "", effort: ai.claude.effort }
    : { ...NO_CLAUDE },
  codex: ai?.codex
    ? { "sign-in": ai.codex["sign-in"], model: ai.codex.model ?? "", effort: ai.codex.effort }
    : { ...NO_CODEX },
  nit: ai?.nit
    ? { provider: ai.nit.provider, model: ai.nit.model ?? "", url: ai.nit.url ?? "", effort: ai.nit.effort }
    : { ...NO_NIT },
  acp: ai?.acp
    ? {
        agent: ai.acp.agent ?? "",
        command: ai.acp.command ?? "",
        model: ai.acp.model ?? "",
        effort: ai.acp.effort ?? "",
      }
    : { ...NO_ACP },
});

/**
 * The `RepoAi` the editor saves: the chosen reviewer, and that reviewer's sub-table when anything
 * in it is set. The other reviewers' tables stay unset, so one save reflects exactly what is shown.
 */
const buildRepoAi = (d: Draft): RepoAi => ({
  reviewer: d.reviewer,
  claude:
    d.reviewer === "claude" && (d.claude["sign-in"] || d.claude.model || d.claude.effort)
      ? { "sign-in": d.claude["sign-in"], model: d.claude.model || null, effort: d.claude.effort }
      : null,
  codex:
    d.reviewer === "codex" && (d.codex["sign-in"] || d.codex.model || d.codex.effort)
      ? { "sign-in": d.codex["sign-in"], model: d.codex.model || null, effort: d.codex.effort }
      : null,
  nit:
    d.reviewer === "nit" && (d.nit.provider || d.nit.model || d.nit.url || d.nit.effort)
      ? { provider: d.nit.provider, model: d.nit.model || null, url: d.nit.url || null, effort: d.nit.effort }
      : null,
  acp:
    d.reviewer === "acp" && (d.acp.agent || d.acp.command || d.acp.model || d.acp.effort)
      ? {
          agent: d.acp.agent || null,
          command: d.acp.command || null,
          model: d.acp.model || null,
          effort: d.acp.effort || null,
        }
      : null,
  account: null,
});

const join = (...xs: (string | null | undefined)[]) => xs.filter((x): x is string => !!x).join(", ");
const signLabel = (s: SignIn | null) => (s === "api-key" ? "API key" : s === "account" ? "account" : null);

/** A row's one-line summary of what an override sets. */
function summarize(ai: RepoAi): string {
  const parts: string[] = [];
  if (ai.reviewer) parts.push(REVIEWER_LABEL[ai.reviewer]);
  if (ai.claude) parts.push(join("Claude", signLabel(ai.claude["sign-in"]), ai.claude.model, ai.claude.effort));
  if (ai.codex) parts.push(join("Codex", signLabel(ai.codex["sign-in"]), ai.codex.model, ai.codex.effort));
  if (ai.nit) parts.push(join("nit", ai.nit.provider, ai.nit.model, ai.nit.url, ai.nit.effort));
  if (ai.acp) parts.push(join("acp", ai.acp.agent, ai.acp.command, ai.acp.model, ai.acp.effort));
  return parts.join("; ") || "Nothing set";
}

/** An override whose reviewer is Claude or Codex, off because that agent isn't signed in. */
function signedOut(entry: RepoAiEntry, claude: AuthStatus | null, codex: AuthStatus | null): string | null {
  if (entry.ai.reviewer === "claude" && entry.ai.claude?.["sign-in"] !== "api-key" && claude?.loggedIn === false)
    return "Claude isn't signed in — AI for this repository is off";
  if (entry.ai.reviewer === "codex" && entry.ai.codex?.["sign-in"] !== "api-key" && codex?.loggedIn === false)
    return "Codex isn't signed in — AI for this repository is off";
  return null;
}

function wayName(runs: AiRuns): string {
  if (!runs.runs) return runs.why || "Nothing can run";
  switch (runs.runs) {
    case "nit":
      return runs.provider ? `${runs.provider} (nit's engine)` : "nit's engine";
    case "claude":
      return "Claude Code";
    case "codex":
      return "Codex";
    case "acp":
      return "Another agent";
  }
}

/**
 * The AI overrides under `[repo."…".ai]`: the list of them, one to add or edit, and the open
 * review's own repository with a shortcut to set an override for it.
 */
export function PerRepository() {
  const { review } = useSettingsRepo();
  const notifications = useService(INotificationService);
  const claude = useQuery(claudeAuthQuery).data ?? null;
  const codex = useQuery(codexAuthQuery).data ?? null;
  const listQ = useQuery(repoAiQuery);
  const nowQ = useQuery(repoAiNowQuery(review));

  // The editor open now: the key it saves to (fixed when editing), and the override it starts from.
  const [editing, setEditing] = useState<{ key: string; fixed: boolean; ai: RepoAi | null } | null>(null);

  const put = async (key: string, ai: RepoAi, after: () => void) => {
    try {
      const list = await api.saveRepoAi(key, ai);
      queryClient.setQueryData(repoAiQuery.queryKey, list);
      if (review) void queryClient.invalidateQueries({ queryKey: repoAiNowQuery(review).queryKey });
      after();
    } catch (e) {
      notifications.error(`Couldn't save the override for ${key}`, { why: reasonOf(e) });
    }
  };
  const save = (key: string, ai: RepoAi) => put(key, ai, () => setEditing(null));
  const remove = (entry: RepoAiEntry) => put(entry.key, EMPTY, () => {});

  const repos = listQ.data?.repos ?? [];

  return (
    <Section
      title="Per repository"
      about="AI choices for one repository, organization or folder, which beat the choices above."
      action={
        <Button size="sm" onClick={() => setEditing({ key: "", fixed: false, ai: null })}>
          Add
        </Button>
      }
    >
      {review ? (
        nowQ.data ? (
          <Now now={nowQ.data} onPick={(key) => setEditing({ key, fixed: false, ai: null })} />
        ) : nowQ.error ? (
          <Unread label="This review" find="effective ai runs repository" onCheck={() => void nowQ.refetch()} />
        ) : (
          <Pending labels={["This review"]} />
        )
      ) : null}

      {listQ.error ? (
        <Unread label="Overrides" find="repository ai override" onCheck={() => void listQ.refetch()} />
      ) : listQ.isPending ? (
        <Pending labels={["Overrides"]} />
      ) : (
        <Card>
          {repos.length ? (
            repos.map((entry) => {
              const warning = signedOut(entry, claude, codex);
              return (
                <Row
                  key={entry.key}
                  label={entry.key}
                  doc={summarize(entry.ai)}
                  find={`${entry.ai.reviewer ?? ""} ${summarize(entry.ai)} override`}
                  hint={
                    warning ? (
                      <span role="alert" className="text-red">
                        {warning}
                      </span>
                    ) : undefined
                  }
                >
                  <Button
                    tone="ghost"
                    size="sm"
                    className="-mr-1"
                    onClick={() => setEditing({ key: entry.key, fixed: true, ai: entry.ai })}
                  >
                    Edit
                  </Button>
                  <Button tone="ghost" size="sm" className="-mr-1.5" onClick={() => remove(entry)}>
                    Remove
                  </Button>
                </Row>
              );
            })
          ) : (
            <Row label="No overrides" doc="Add one to make a repository review differently." find="override repository">
              <Button size="sm" onClick={() => setEditing({ key: "", fixed: false, ai: null })}>
                Add
              </Button>
            </Row>
          )}
        </Card>
      )}

      {editing ? (
        <Editor
          key={editing.key}
          initialKey={editing.key}
          fixed={editing.fixed}
          initialAi={editing.ai}
          onCancel={() => setEditing(null)}
          onSave={save}
        />
      ) : null}
    </Section>
  );
}

/** The open review's repository, what runs on it now, and the scopes an override can be set for. */
function Now({ now, onPick }: { now: RepoAiNow; onPick: (key: string) => void }) {
  const meta = [now.origin, now.organization, now.folder].filter((x): x is string => !!x).join(" · ");
  return (
    <Card>
      <Row label={now.repo} doc={meta || undefined} find={`this review effective ai runs ${now.repo} ${meta}`}>
        <Status tone={now.effective.runs ? "bg-green" : "bg-orange"} text={wayName(now.effective)} />
      </Row>
      <Row
        label="Set for"
        doc="Add an override for just one scope; the narrowest in effect wins."
        find="override scope repository organization folder"
      >
        <Button size="sm" onClick={() => onPick(now.repo)}>
          Repository
        </Button>
        <Button size="sm" disabled={!now.organization} onClick={() => now.organization && onPick(now.organization)}>
          Organization
        </Button>
        <Button size="sm" disabled={!now.folder} onClick={() => now.folder && onPick(now.folder)}>
          Folder
        </Button>
      </Row>
    </Card>
  );
}

/** Add or edit one override: the reviewer, and the fields that reviewer has. */
function Editor({
  initialKey,
  fixed,
  initialAi,
  onSave,
  onCancel,
}: {
  initialKey: string;
  fixed: boolean;
  initialAi: RepoAi | null;
  onSave: (key: string, ai: RepoAi) => Promise<unknown>;
  onCancel: () => void;
}) {
  const [key, setKey] = useState(initialKey);
  const [draft, setDraft] = useState<Draft>(() => draftOf(initialAi));
  const d = draft;
  const set = (patch: Partial<Draft>) => setDraft((prev) => ({ ...prev, ...patch }));
  const setClaude = (c: Partial<ClaudeDraft>) => setDraft((prev) => ({ ...prev, claude: { ...prev.claude, ...c } }));
  const setCodex = (c: Partial<CodexDraft>) => setDraft((prev) => ({ ...prev, codex: { ...prev.codex, ...c } }));
  const setNit = (c: Partial<NitDraft>) => setDraft((prev) => ({ ...prev, nit: { ...prev.nit, ...c } }));
  const setAcp = (c: Partial<AcpDraft>) => setDraft((prev) => ({ ...prev, acp: { ...prev.acp, ...c } }));

  return (
    <Card>
      <Row
        label="Repository"
        doc="The repository, organization or folder this override applies to."
        find="key repo repository organization folder"
        wide
      >
        {fixed ? (
          <code className="max-w-full truncate rounded-control bg-inset px-2.5 py-1.5 font-mono text-caption text-ink-2">
            {key}
          </code>
        ) : (
          <Field
            value={key}
            onChange={(e) => setKey(e.target.value)}
            placeholder="github.com/owner/repo"
            aria-label="Repository key"
            className="font-mono"
          />
        )}
      </Row>

      <Row label={SETTINGS.reviewer.label} doc={SETTINGS.reviewer.doc} find={SETTINGS.reviewer.find} wide>
        <Segmented
          label={SETTINGS.reviewer.label}
          value={d.reviewer}
          options={REVIEWERS}
          onChange={(v) => set({ reviewer: v })}
        />
      </Row>

      {d.reviewer === "claude" ? (
        <ClaudeFields claude={d.claude} set={setClaude} />
      ) : d.reviewer === "codex" ? (
        <CodexFields codex={d.codex} set={setCodex} />
      ) : d.reviewer === "nit" ? (
        <NitFields nit={d.nit} set={setNit} />
      ) : d.reviewer === "acp" ? (
        <AcpFields acp={d.acp} set={setAcp} />
      ) : null}

      <Row label="" find="">
        <div className="flex items-center gap-2">
          <Button tone="ghost" onClick={onCancel}>
            Cancel
          </Button>
          <Button tone="primary" disabled={!key.trim()} onClick={() => onSave(key.trim(), buildRepoAi(draft))}>
            Save
          </Button>
        </div>
      </Row>
    </Card>
  );
}

function ClaudeFields({ claude, set }: { claude: ClaudeDraft; set: (c: Partial<ClaudeDraft>) => void }) {
  return (
    <>
      <Row
        label="Sign in"
        doc="How this repository's Claude signs in."
        find={`${SETTINGS.reviewer.find} sign in account key`}
      >
        <Select
          label="Sign in"
          value={claude["sign-in"] ?? ""}
          options={SIGNS}
          onChange={(v) => set({ "sign-in": v === "" ? null : (v as SignIn) })}
        />
      </Row>
      <Row label="Model" doc={SETTINGS.model.doc} find="model claude" wide>
        <Field
          value={claude.model}
          onChange={(e) => set({ model: e.target.value })}
          placeholder="default"
          aria-label="Model"
          className="font-mono"
        />
      </Row>
      <Row label="Effort" find="effort thinking reasoning">
        <Select
          label="Effort"
          value={claude.effort ?? ""}
          options={EFFORTS}
          onChange={(v) => set({ effort: v === "" ? null : (v as ClaudeEffort) })}
        />
      </Row>
    </>
  );
}

function CodexFields({ codex, set }: { codex: CodexDraft; set: (c: Partial<CodexDraft>) => void }) {
  return (
    <>
      <Row
        label="Sign in"
        doc="How this repository's Codex signs in."
        find={`${SETTINGS.reviewer.find} sign in account key`}
      >
        <Select
          label="Sign in"
          value={codex["sign-in"] ?? ""}
          options={SIGNS}
          onChange={(v) => set({ "sign-in": v === "" ? null : (v as SignIn) })}
        />
      </Row>
      <Row label="Model" doc={SETTINGS.codexModel.doc} find="model codex" wide>
        <Field
          value={codex.model}
          onChange={(e) => set({ model: e.target.value })}
          placeholder="Default"
          aria-label="Model"
          className="font-mono"
        />
      </Row>
      <Row label="Reasoning" find="effort thinking reasoning">
        <Select
          label="Reasoning"
          value={codex.effort ?? ""}
          options={CODEX_EFFORTS}
          onChange={(v) => set({ effort: v === "" ? null : (v as CodexEffort) })}
        />
      </Row>
    </>
  );
}

function NitFields({ nit, set }: { nit: NitDraft; set: (c: Partial<NitDraft>) => void }) {
  return (
    <>
      <Row
        label="Provider"
        doc="Whose API nit's engine calls. Auto is the first key saved."
        find="provider api key anthropic openai compatible"
      >
        <Select
          label="Provider"
          value={nit.provider ?? ""}
          options={PROVIDERS}
          onChange={(v) => set({ provider: v === "" ? null : (v as Provider) })}
        />
      </Row>
      <Row label="Model" doc={SETTINGS.nitModel.doc} find="model gpt claude qwen llama" wide>
        <Field
          value={nit.model}
          onChange={(e) => set({ model: e.target.value })}
          placeholder="The provider's name for it"
          aria-label="Model"
          className="font-mono"
        />
      </Row>
      <Row label="Model server" doc={SETTINGS.nitUrl.doc} find="url address server openai compatible local" wide>
        <Field
          value={nit.url}
          onChange={(e) => set({ url: e.target.value })}
          placeholder="http://localhost:11434/v1"
          aria-label="Model server"
          className="font-mono"
        />
      </Row>
      <Row label="Effort" doc={SETTINGS.nitEffort.doc} find="effort thinking reasoning">
        <Select
          label="Effort"
          value={nit.effort ?? ""}
          options={EFFORTS}
          onChange={(v) => set({ effort: v === "" ? null : (v as ClaudeEffort) })}
        />
      </Row>
    </>
  );
}

function AcpFields({ acp, set }: { acp: AcpDraft; set: (c: Partial<AcpDraft>) => void }) {
  return (
    <>
      <Row label="Agent" doc="The agent by its id in the ACP registry." find="acp agent" wide>
        <Field
          value={acp.agent}
          onChange={(e) => set({ agent: e.target.value })}
          placeholder="opencode"
          aria-label="Agent"
          className="font-mono"
        />
      </Row>
      <Row label="Command" doc={SETTINGS.acpCommand.doc} find="acp agent client protocol command custom" wide>
        <Field
          value={acp.command}
          onChange={(e) => set({ command: e.target.value })}
          placeholder="my-agent --acp"
          aria-label="Command"
          className="font-mono"
        />
      </Row>
      <Row label="Model" find="model acp" wide>
        <Field
          value={acp.model}
          onChange={(e) => set({ model: e.target.value })}
          placeholder="The agent's name for it"
          aria-label="Model"
          className="font-mono"
        />
      </Row>
      <Row label="Effort" find="effort thinking reasoning" wide>
        <Field
          value={acp.effort}
          onChange={(e) => set({ effort: e.target.value })}
          placeholder="The agent's effort"
          aria-label="Effort"
          className="font-mono"
        />
      </Row>
    </>
  );
}
