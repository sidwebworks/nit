import type { ColorMode, ColorScheme, ThemeCatalog } from "@pierre/theming";
import { detectPlatform } from "@tanstack/react-hotkeys";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { ProChip } from "../ai/ProChip";
import icon from "../assets/icon.svg";
import { openDocs } from "../docs/links";
import { api, type IntelProvider, Locked } from "../platform/api";
import { IClipboardService } from "../platform/clipboardService";
import { appScheme, bookmarklet } from "../platform/hostLinks";
import { IKeybindingService } from "../platform/keybindingService";
import { ILicenseService } from "../platform/licenseService";
import { IPreferencesService } from "../platform/preferencesService";
import {
  aboutQuery,
  agentChoicesQuery,
  agentsQuery,
  claudeAuthQuery,
  codexAuthQuery,
  commandsQuery,
  compatibleKeyQuery,
  githubAccountQuery,
  LIVE,
  modelsQuery,
  queryClient,
} from "../platform/query";
import { useStore } from "../platform/state";
import { IThemeService, themeNameFor, useTheme } from "../platform/themeService";
import type { AuthStatus, CommandSetting, CommandSettings, KnownAgent, Prefs } from "../platform/types";
import { IUpdateService, stepLabel } from "../platform/updateService";
import { useServerSwitch } from "../platform/useServerSwitch";
import { useService, useServices } from "../platform/useService";
import { Dot, MOVING, STATE } from "../review/outline/IntelStatus";
import { Button } from "../ui/Button";
import { Chip } from "../ui/Chip";
import { Copy, Download, NavArrowLeft, NavArrowRight, WarningTriangle } from "../ui/icons";
import { Spinner } from "../ui/Spinner";
import { Switch } from "../ui/Switch";
import { Tooltip } from "../ui/Tooltip";
import { keyOwner } from "./keyOwner";
import { Features, LicenseSettings, TrialLink } from "./LicenseSettings";
import { refreshConfig, useEntry } from "./SettingsConfig";
import {
  Card,
  Cmd,
  Example,
  Page,
  Patterns,
  Pending,
  Row,
  SecretField,
  Section,
  Segmented,
  Select,
  Setting,
  Status,
  TextField,
} from "./SettingsControls";
import { type Def, LEAVE_OUT, PRESETS, presetOf, SET_ASIDE, SETTINGS } from "./SettingsDefs";
import { ChangeSample, CodeSample, NoiseSample } from "./SettingsPreview";
import { RepoPicker, useSettingsRepo } from "./SettingsRepo";
import { useUpdateProgress } from "./useUpdateProgress";

/** The pages of Settings: what each one holds, in the order the sidebar lists them. */

// ---------- Appearance

// Shiki's themes have ids only (night-owl, github-dark-dimmed); show them as names.
const WORDS: Record<string, string> = { github: "GitHub", vs: "VS", vscode: "VS Code", gruvbox: "Gruvbox", hc: "HC" };
const pretty = (id: string) =>
  id
    .split("-")
    .map((w) => WORDS[w] ?? w.charAt(0).toUpperCase() + w.slice(1))
    .join(" ");
const themeOptions = (catalog: ThemeCatalog, scheme: ColorScheme) =>
  catalog.getThemes({ colorScheme: scheme }).map((t) => ({ value: t.name, label: t.displayName ?? pretty(t.name) }));

const MODES: { value: ColorMode; label: string }[] = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

/** The themes nit starts with, for marking a changed pick and resetting it. */
const DEFAULT_THEME: Record<ColorScheme, string> = { light: "night-owl-light", dark: "vesper" };

const STEP =
  "flex size-6 shrink-0 items-center justify-center rounded-chip text-ink-3 transition-transform active:scale-97 hover:bg-hover hover:text-ink";

/** A theme for one colour scheme: the list, and arrows to walk it with the example following. */
function ThemeRow({ scheme }: { scheme: ColorScheme }) {
  const themes = useService(IThemeService);
  const t = useTheme();
  const options = themeOptions(themes.catalog, scheme);
  const value = themeNameFor(t, scheme);
  const set = (v: string) => void themes.selectTheme(scheme, v);
  const step = (d: number) => {
    const at = options.findIndex((o) => o.value === value);
    set(options[(at + d + options.length) % options.length].value);
  };
  return (
    <Row
      label={scheme === "light" ? "Light theme" : "Dark theme"}
      configKey={`appearance.${scheme}-theme`}
      find="colour color scheme"
      changed={value !== DEFAULT_THEME[scheme]}
      onReset={() => set(DEFAULT_THEME[scheme])}
    >
      {/* One control: the list, with a step either side to walk it while the example follows. */}
      <div className="flex h-7 items-center rounded-control bg-field p-0.5 inset-ring inset-ring-line">
        <button type="button" aria-label="Previous theme" className={STEP} onClick={() => step(-1)}>
          <NavArrowLeft width={14} height={14} />
        </button>
        <Select label={`${scheme} theme`} value={value} options={options} onChange={set} width="h-6! w-[148px]" bare />
        <button type="button" aria-label="Next theme" className={STEP} onClick={() => step(1)}>
          <NavArrowRight width={14} height={14} />
        </button>
      </div>
    </Row>
  );
}

export function Appearance() {
  const themes = useService(IThemeService);
  const t = useTheme();
  return (
    <Page title="Appearance" about="The theme and the size of code, in every review.">
      <Section>
        <Card>
          <Row
            label="Mode"
            configKey="appearance.theme"
            find="colour color dark light system scheme"
            changed={t.mode !== "system"}
            onReset={() => void themes.selectColorMode("system")}
          >
            <Segmented
              label="Colour mode"
              value={t.mode}
              options={MODES}
              onChange={(m: ColorMode) => void themes.selectColorMode(m)}
            />
          </Row>
          <ThemeRow scheme="light" />
          <ThemeRow scheme="dark" />
          <Setting def={SETTINGS.fontSize} />
          <Example>
            <CodeSample />
          </Example>
        </Card>
      </Section>
    </Page>
  );
}

// ---------- Diff

/** A left-out kind of change, dimmed while its switch leaves it out. */
function NoiseExample({ id, def }: { id: string; def: Def }) {
  return <NoiseSample id={id} out={useStore(def.get) === true} />;
}

export function Diff() {
  const preferences = useService(IPreferencesService);
  const p = useStore((s) => s.prefs);
  const preset = presetOf(p);
  return (
    <Page
      title="Diff"
      about="How a change is drawn, and what is kept out of your way."
      action={
        <Select
          label="Preset"
          prefix="Preset"
          value={preset}
          options={preset === "custom" ? [...PRESETS, { value: "custom", label: "Custom" }] : PRESETS}
          onChange={(v) => preferences.updatePreferences(PRESETS.find((x) => x.value === v)?.set ?? {})}
        />
      }
    >
      <Section>
        <Card>
          <Setting def={SETTINGS.layout} />
          <Setting def={SETTINGS.indicators} />
          <Setting def={SETTINGS.inlineChanges} />
          <Setting def={SETTINGS.wrap} />
          <Example>
            <ChangeSample />
          </Example>
        </Card>
      </Section>
      <Section title="Leave out" about="Changes that alter nothing you need to read">
        <Card>
          {LEAVE_OUT.map(({ id, def }) => (
            <Setting key={id} def={def} example={<NoiseExample id={id} def={def} />} />
          ))}
        </Card>
      </Section>
      <Section title="Set aside" about="Files kept out of the list; search and links still open them">
        <Card>
          {SET_ASIDE.map((def) => {
            // Generated, tests and docs take your own patterns: files.generated beside diff.hide.generated.
            const kind = def.configKey?.replace("diff.hide.", "");
            const yours = kind && kind !== "viewed" ? `files.${kind}` : undefined;
            return (
              <Setting
                key={def.label}
                def={def}
                before={yours ? <Patterns label={def.label} configKey={yours} /> : undefined}
              />
            );
          })}
        </Card>
      </Section>
    </Page>
  );
}

// ---------- AI

type Auth = AuthStatus | null;

/** A reviewer's sign-in as an indicator: signed in how, or what's missing. */
export function authStatus(name: string, a: Auth, usingKey: boolean) {
  if (!a) return { tone: "bg-ink-3", text: "Checking…", ok: true };
  if (!a.installed) return { tone: "bg-orange", text: `${name} isn't installed`, ok: false };
  if (usingKey)
    return a.hasKey
      ? { tone: "bg-green", text: "Using your API key", ok: true }
      : { tone: "bg-orange", text: "No API key saved", ok: false };
  return a.loggedIn
    ? {
        tone: "bg-green",
        text: a.method ? (a.method === "claude.ai" ? "Claude subscription" : a.method) : "Signed in",
        ok: true,
      }
    : { tone: "bg-orange", text: "Not signed in", ok: false };
}

/** The reviewer's value for an agent started by a command you give, not one nit knows by name. */
const CUSTOM = "custom";

/** Whether an API key has something to run on: a key saved for its provider, or a model server. */
export function engineReady(p: Prefs, claude: Auth, codex: Auth) {
  const anthropic = !!claude?.hasKey;
  const openai = !!codex?.hasKey;
  const server = !!p.nitUrl.trim();
  if (p.nitProvider === "anthropic") return anthropic;
  if (p.nitProvider === "openai") return openai;
  if (p.nitProvider === "compatible") return server;
  return anthropic || openai || server;
}

/**
 * What runs AI when nothing is picked: your subscription when Claude Code is signed in, else a
 * saved API key, else Claude Code (which then says to sign in). The server decides the same way.
 */
export function runsWith(p: Prefs, claude: Auth, codex: Auth) {
  if (p.reviewer !== "auto") return p.reviewer;
  const signedIn = !!claude?.installed && !!claude.loggedIn && p.auth !== "apiKey";
  return engineReady(p, claude, codex) && !signedIn ? "nit" : "claude";
}

type Provider = Exclude<Prefs["nitProvider"], "auto">;

/** Whose API a key runs on: the one picked, else the first that has something saved. */
const providerOf = (p: Prefs, claude: Auth, codex: Auth): Provider =>
  p.nitProvider !== "auto"
    ? p.nitProvider
    : claude?.hasKey
      ? "anthropic"
      : codex?.hasKey
        ? "openai"
        : p.nitUrl.trim()
          ? "compatible"
          : "anthropic";

/**
 * The provider of the API key AI runs on, or null when it runs on a subscription. An agent set to
 * run on a key (a choice from before there was one way to) is an API key to the reader too.
 */
function keyProvider(p: Prefs, claude: Auth, codex: Auth): Provider | null {
  const runs = runsWith(p, claude, codex);
  if (runs === "nit") return providerOf(p, claude, codex);
  if (runs === "claude" && p.auth === "apiKey") return "anthropic";
  if (runs === "codex" && p.codexAuth === "apiKey") return "openai";
  return null;
}

const PROVIDERS: { value: Provider; label: string }[] = [
  { value: "anthropic", label: "Anthropic" },
  { value: "openai", label: "OpenAI" },
  { value: "compatible", label: "Another server" },
];

/** An API key: whose it is, the key, and the model. */
function ApiKey({ provider, claude, codex }: { provider: Provider; claude: Auth; codex: Auth }) {
  const p = useStore((s) => s.prefs);
  const preferences = useService(IPreferencesService);
  const serverKey = useQuery(compatibleKeyQuery).data?.hasKey;
  const runs = runsWith(p, claude, codex);
  return (
    <>
      <Row
        label="Provider"
        find="anthropic openai openrouter ollama lm studio compatible api"
        configKey="ai.nit.provider"
      >
        <Select
          label="Provider"
          value={provider}
          options={PROVIDERS}
          onChange={(v: string) => preferences.updatePreferences({ reviewer: "nit", nitProvider: v as Provider })}
        />
      </Row>
      {provider === "anthropic" ? (
        <Row label="API key" find="anthropic secret claude" wide>
          <SecretField
            label="Anthropic API key"
            placeholder="sk-ant-…"
            saved={!!claude?.hasKey}
            elsewhere={(key) =>
              keyOwner(key) === "openai"
                ? {
                    says: "That's an OpenAI key.",
                    action: "Save it for OpenAI",
                    move: async (k) => {
                      const { hasKey } = await api.saveCodexKey(k);
                      queryClient.setQueryData(codexAuthQuery.queryKey, (a) => (a ? { ...a, hasKey } : a));
                      preferences.updatePreferences({ reviewer: "nit", nitProvider: "openai" });
                    },
                  }
                : null
            }
            store={async (key) => {
              const { hasKey } = await api.saveClaudeKey(key);
              queryClient.setQueryData(claudeAuthQuery.queryKey, (a) => (a ? { ...a, hasKey } : a));
              return hasKey;
            }}
          />
        </Row>
      ) : provider === "openai" ? (
        <Row label="API key" find="openai secret gpt" wide>
          <SecretField
            label="OpenAI API key"
            placeholder="sk-…"
            saved={!!codex?.hasKey}
            elsewhere={(key) =>
              keyOwner(key) === "anthropic"
                ? {
                    says: "That's an Anthropic key.",
                    action: "Save it for Anthropic",
                    move: async (k) => {
                      const { hasKey } = await api.saveClaudeKey(k);
                      queryClient.setQueryData(claudeAuthQuery.queryKey, (a) => (a ? { ...a, hasKey } : a));
                      preferences.updatePreferences({ reviewer: "nit", nitProvider: "anthropic" });
                    },
                  }
                : null
            }
            store={async (key) => {
              const { hasKey } = await api.saveCodexKey(key);
              queryClient.setQueryData(codexAuthQuery.queryKey, (a) => (a ? { ...a, hasKey } : a));
              return hasKey;
            }}
          />
        </Row>
      ) : (
        <>
          <Setting def={SETTINGS.nitUrl} />
          <Row label="API key" doc="Only if the server wants one." find="openrouter secret compatible" wide>
            <SecretField
              label="The server's API key"
              placeholder="Its API key"
              saved={!!serverKey}
              store={async (key) => {
                const r = await api.saveCompatibleKey(key);
                queryClient.setQueryData(compatibleKeyQuery.queryKey, r);
                return r.hasKey;
              }}
            />
          </Row>
        </>
      )}
      {/* Each asked of the provider this key is for; a key an agent runs on has that agent's own setting. */}
      <ModelRow
        source={provider}
        def={runs === "claude" ? SETTINGS.model : runs === "codex" ? SETTINGS.codexModel : SETTINGS.nitModel}
        ready={
          runs === "nit" &&
          (provider === "anthropic" ? !!claude?.hasKey : provider === "openai" ? !!codex?.hasKey : !!p.nitUrl.trim())
        }
        asked={provider === "compatible" ? `${p.nitUrl.trim()}:${serverKey}` : "key"}
      />
      <Setting
        def={runs === "claude" ? SETTINGS.effort : runs === "codex" ? SETTINGS.codexEffort : SETTINGS.nitEffort}
      />
    </>
  );
}

/** A subscription: the agent you are signed in to, its sign-in, and its model. */
function Subscription({
  found,
  claude,
  codex,
  listed,
  onCheck,
}: {
  found: KnownAgent[];
  claude: Auth;
  codex: Auth;
  /** The agents were asked for: one not among them isn't on this machine. */
  listed: boolean;
  onCheck: () => void;
}) {
  const p = useStore((s) => s.prefs);
  const preferences = useService(IPreferencesService);
  const runs = runsWith(p, claude, codex);
  const which = runs === "acp" ? "other" : runs === "codex" ? "codex" : "claude";
  const agent = found.find((a) => a.id === p.acpAgent);
  // Another agent has other models: what was chosen for the last one doesn't carry over.
  const other = (id: string) =>
    preferences.updatePreferences({ reviewer: "acp", acpAgent: id === CUSTOM ? "" : id, acpModel: "", acpEffort: "" });
  const pick = (v: string) =>
    v === "claude"
      ? preferences.updatePreferences({ reviewer: "claude", auth: "login" })
      : v === "codex"
        ? preferences.updatePreferences({ reviewer: "codex", codexAuth: "login" })
        : other(found[0]?.id ?? CUSTOM);
  return (
    <>
      <Row
        label="Agent"
        find={`claude codex acp agent gemini antigravity opencode ${found.map((a) => a.name).join(" ")}`}
      >
        <Select
          label="Agent"
          value={which}
          options={[
            { value: "claude", label: "Claude Code" },
            { value: "codex", label: "Codex" },
            { value: "other", label: "Other agent" },
          ]}
          onChange={pick}
        />
      </Row>
      {which === "claude" ? (
        <>
          <Row
            label="Account"
            find="sign in login status"
            hint={
              claude && !claude.installed ? (
                "Install Claude Code, then sign in"
              ) : claude && !claude.loggedIn ? (
                <>
                  Run <Cmd>claude</Cmd>, then <Cmd>/login</Cmd>
                </>
              ) : undefined
            }
          >
            <Status {...authStatus("Claude Code", claude, false)} onCheck={onCheck} />
          </Row>
          <ModelRow source="claude" def={SETTINGS.model} ready={!!claude?.installed} asked={claude?.method ?? ""} />
          <Setting def={SETTINGS.effort} />
        </>
      ) : which === "codex" ? (
        <>
          <Row
            label="Account"
            find="sign in login status"
            hint={
              codex && !codex.installed ? (
                <>
                  Install it: <Cmd>brew install codex</Cmd>
                </>
              ) : codex && !codex.loggedIn ? (
                <>
                  Run <Cmd>codex login</Cmd>
                </>
              ) : undefined
            }
          >
            <Status {...authStatus("Codex", codex, false)} onCheck={onCheck} />
          </Row>
          <ModelRow source="codex" def={SETTINGS.codexModel} ready={!!codex?.installed} asked={codex?.method ?? ""} />
          <Setting def={SETTINGS.codexEffort} />
        </>
      ) : (
        <>
          <Row
            label="Which"
            doc="On its own sign-in. Applying comments still uses Claude Code."
            find="acp agent client protocol path installed"
            hint={
              p.acpAgent && listed && !agent ? (
                <>
                  Install it, or pick another: nit looks for it on your <Cmd>PATH</Cmd>
                </>
              ) : undefined
            }
          >
            <Select
              label="Which agent"
              value={p.acpAgent || CUSTOM}
              options={[
                ...found.map((a) => ({ value: a.id, label: a.name })),
                // One named in config.toml that isn't on this machine is still what is chosen.
                ...(p.acpAgent && !agent ? [{ value: p.acpAgent, label: p.acpAgent }] : []),
                { value: CUSTOM, label: "By its command" },
              ]}
              onChange={other}
            />
          </Row>
          {p.acpAgent ? null : <Setting def={SETTINGS.acpCommand} />}
          {(p.acpAgent ? agent : p.acpCommand.trim()) ? (
            <AgentChoices agent={p.acpAgent} command={p.acpCommand.trim()} />
          ) : null}
        </>
      )}
    </>
  );
}

type ModelSource = Provider | "claude" | "codex";
const SOURCE_NAME: Record<ModelSource, string> = {
  anthropic: "Anthropic",
  openai: "OpenAI",
  compatible: "the server",
  claude: "Claude Code",
  codex: "Codex",
};

/**
 * The model, picked from what its source offers now: a provider's own list on the key saved for
 * it, or the agent's. nit keeps no list of its own, so a model that came out yesterday is there
 * and one that was retired is not. The saved choice stays in the list when the source no longer
 * names it. While the source can't be asked (nothing saved to ask with, the agent not installed,
 * no answer) the model is a name to type, and the row above it says why.
 */
function ModelRow({
  source,
  def,
  ready,
  asked,
}: {
  source: ModelSource;
  def: Def;
  /** There is something to ask the source with: its key saved, the agent installed. */
  ready: boolean;
  /** What that is, in a word: when it changes the source is asked again. */
  asked: string;
}) {
  const services = useServices();
  const license = useService(ILicenseService);
  const value = String(useStore(def.get));
  const q = useQuery({ ...modelsQuery(source, asked), enabled: ready });
  const from = SOURCE_NAME[source];
  if (!ready) return <Setting def={def} />;
  if (q.isPending)
    return (
      <Row label={def.label} find={def.find}>
        <Status tone="bg-ink-3" text={`Asking ${from}…`} />
      </Row>
    );
  // Community: asking an agent starts it, which is AI. The way to nit Pro, as other AI features give.
  if (q.error instanceof Locked)
    return (
      <Row label={def.label} find={def.find} doc={q.error.message}>
        <span className="flex min-w-0 items-center gap-2">
          <ProChip />
          <Button tone="ghost" className="-mr-1.5" onClick={() => license.openProSettings()}>
            nit Pro
          </Button>
        </span>
      </Row>
    );
  const error = q.data?.error ?? (q.isError ? `nit couldn't ask ${from} for its models.` : undefined);
  const listed = q.data?.models ?? [];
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
  const options = [
    { value: own, label: "Default" },
    ...listed.filter((m) => m.id !== own).map((m) => ({ value: m.id, label: m.name })),
    // Picked before, and no longer listed: still what is chosen.
    ...(value !== own && !listed.some((m) => m.id === value) ? [{ value, label: value }] : []),
  ];
  return (
    <Row
      label={def.label}
      doc={`From ${from}'s own list.`}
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
 * The value that leaves a choice at the agent's own. Not a word an agent could list: OpenCode
 * has an effort it calls `default`.
 */
const OWN = "\u0000own";

/**
 * The model and the effort of an agent reached over ACP, from what the agent itself offers: it
 * is asked when this shows. Each stays the agent's own until one is picked.
 */
function AgentChoices({ agent, command }: { agent: string; command: string }) {
  const p = useStore((s) => s.prefs);
  const preferences = useService(IPreferencesService);
  const license = useService(ILicenseService);
  const q = useQuery(agentChoicesQuery(agent, command));
  const ask = () => void q.refetch();
  if (q.isPending)
    return (
      <Row label="Model" find="effort thinking reasoning">
        <Status tone="bg-ink-3" text="Asking the agent…" />
      </Row>
    );
  // Community: asking starts the agent, which is AI. The way to nit Pro, as other AI features give.
  if (q.error instanceof Locked)
    return (
      <Row label="Model" find="effort thinking reasoning" doc={q.error.message}>
        <span className="flex min-w-0 items-center gap-2">
          <ProChip />
          <Button tone="ghost" className="-mr-1.5" onClick={() => license.openProSettings()}>
            nit Pro
          </Button>
        </span>
      </Row>
    );
  const error = q.data?.error ?? (q.isError ? "nit couldn't ask the agent." : undefined);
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
    const choice = q.data?.choices?.find((c) => c.category === category);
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
      <Row
        key={pref}
        label={label}
        doc={`From the agent's own list (${choice.name}). Default is whatever the agent uses.`}
        find={find}
        changed={!!chosen}
        onReset={() => set(OWN)}
      >
        <Select label={label} value={chosen || OWN} options={options} onChange={set} />
      </Row>
    );
  });
}

const WAYS: { value: "subscription" | "key"; label: string }[] = [
  { value: "subscription", label: "Subscription" },
  { value: "key", label: "API key" },
];

export function Ai() {
  const p = useStore((s) => s.prefs);
  const preferences = useService(IPreferencesService);
  const claudeQ = useQuery(claudeAuthQuery);
  const codexQ = useQuery(codexAuthQuery);
  const agentsQ = useQuery(agentsQuery);
  const claude: Auth = claudeQ.data ?? null;
  const codex: Auth = codexQ.data ?? null;
  const found = agentsQ.data ?? [];
  const check = () => {
    void claudeQ.refetch();
    void codexQ.refetch();
    void agentsQ.refetch();
  };
  const provider = keyProvider(p, claude, codex);
  // Back to a subscription: Claude Code, unless Codex is the one signed in.
  const codexOnly = !!codex?.loggedIn && !claude?.loggedIn;
  const pick = (way: "subscription" | "key") =>
    preferences.updatePreferences(
      way === "key"
        ? { reviewer: "nit" }
        : codexOnly
          ? { reviewer: "codex", codexAuth: "login" }
          : { reviewer: "claude", auth: "login" },
    );
  return (
    <Page title="AI" about="What runs AI with you: your subscription, or an API key.">
      <Section>
        <Card>
          <Row
            label={SETTINGS.reviewer.label}
            doc={SETTINGS.reviewer.doc}
            find={SETTINGS.reviewer.find}
            configKey={SETTINGS.reviewer.configKey}
            changed={p.reviewer !== "auto"}
            onReset={() => preferences.updatePreferences({ reviewer: "auto" })}
          >
            <Segmented
              label={SETTINGS.reviewer.label}
              value={provider ? "key" : "subscription"}
              options={WAYS}
              onChange={pick}
            />
          </Row>
          {provider ? (
            <ApiKey provider={provider} claude={claude} codex={codex} />
          ) : (
            <Subscription found={found} claude={claude} codex={codex} listed={!!agentsQ.data} onCheck={check} />
          )}
        </Card>
      </Section>
      <Section>
        <Card>
          <Setting def={SETTINGS.nits} />
          <Setting def={SETTINGS.guided} />
          <Row
            label="Project guidelines"
            doc="The reviewer follows the project's own rules."
            more="Read from the base branch, so a pull request can't rewrite them: AGENTS.md, CLAUDE.md, REVIEW.md, BUGBOT.md, .claude/rules and Copilot's instructions."
            find="agents.md claude.md review.md bugbot rules copilot cursor instructions"
          >
            {null}
          </Row>
        </Card>
      </Section>
      <Learned />
    </Page>
  );
}

/** A switch nit didn't save, as its row says it: "On wasn't saved: …", with Try again. */
const switchNotSaved = ({ why, on }: { why: string; on: boolean }, retry: () => void) => ({
  said: `${on ? "On" : "Off"} wasn't saved: ${why.replace(/\.?$/, ".")}`,
  retry,
});

/** What co-review has learned from the proposals dismissed in this repository, and a way to forget it. */
function Learned() {
  const { review } = useSettingsRepo();
  const key = ["learned", review ?? ""];
  const q = useQuery({ queryKey: key, queryFn: () => api.learned(review), enabled: !!review, ...LIVE });
  const learned = q.data;
  const [refused, setRefused] = useState<string | null>(null);
  // The button shows it is working while this runs.
  const forget = async () => {
    try {
      await api.clearLearned(review);
      setRefused(null);
      queryClient.setQueryData(key, { lines: [], count: 0 });
    } catch (e) {
      setRefused(e instanceof Error ? e.message : "nit didn't answer.");
    }
  };
  // Learned in one repository: nothing to show before nit has reviewed one.
  if (!review) return null;
  return (
    <Section
      title="What co-review has learned"
      about="From the proposals you dismissed in this repository. It stays on this machine"
      action={<RepoPicker />}
    >
      <Card>
        <Row
          label="Dismissed proposals"
          meta={learned?.count ? String(learned.count) : undefined}
          doc={
            learned?.count
              ? undefined
              : "Nothing yet. When you dismiss proposed comments, co-review learns to raise fewer like them, here on this machine."
          }
          find="learned dismissed proposals forget co-review memory"
          failed={
            refused ? { said: `Not forgotten: ${refused.replace(/\.?$/, ".")}`, retry: () => void forget() } : undefined
          }
        >
          {learned?.count ? (
            <Button tone="ghost" size="sm" className="-mr-1.5" onClick={() => forget()}>
              Forget
            </Button>
          ) : null}
        </Row>
        {learned?.lines.length ? (
          <ul className="flex flex-col gap-0.5 px-4 pb-3">
            {learned.lines.map((line) => (
              <li key={line} title={line} className="truncate text-caption text-ink-2">
                {line}
              </li>
            ))}
          </ul>
        ) : null}
      </Card>
    </Section>
  );
}

// ---------- Connections

function GitHub() {
  const { review } = useSettingsRepo();
  const q = useQuery(githubAccountQuery(review));
  // No answer means no GitHub remote: the server only fails this when there's no repo to ask about.
  const a = q.isError ? null : q.data;
  if (a === undefined)
    return (
      <Section title="GitHub">
        <Pending labels={["Account", "Token"]} />
      </Section>
    );
  if (a === null)
    return (
      <Section title="GitHub">
        <Card>
          <Row label="Account" find="sign in login token">
            <Status tone="bg-ink-3" text="This repository has no GitHub remote" />
          </Row>
        </Card>
      </Section>
    );
  const via = a.source === "nit" ? "token" : "GitHub CLI";
  const status = a.login
    ? { tone: "bg-green", text: `${a.login} · ${via}` }
    : a.source
      ? { tone: "bg-red", text: `The ${via} login was refused` }
      : { tone: "bg-orange", text: "Not signed in" };
  return (
    <Section title="GitHub">
      <Card>
        <Row
          label="Account"
          find="sign in login"
          hint={
            a.login ? undefined : (
              <>
                Run <Cmd>gh auth login</Cmd>, or add a token
              </>
            )
          }
        >
          <Status {...status} onCheck={() => void q.refetch()} />
        </Row>
        <Row
          label="Token"
          doc="Optional, used instead of the GitHub CLI's login."
          more="Fine-grained: Pull requests read and write, Checks and Commit statuses read. Classic: repo."
          find="pat secret key scopes permissions fine-grained classic repo"
          wide
        >
          <SecretField
            label="GitHub token"
            placeholder="github_pat_…"
            saved={a.saved}
            store={async (token) => {
              const next = await api.saveGitHubToken(token, review);
              queryClient.setQueryData(githubAccountQuery(review).queryKey, next);
              return next.saved;
            }}
          />
        </Row>
        <OpenFromGitHub />
        <Setting def={SETTINGS.pollSeconds} />
        <Setting def={SETTINGS.syncViewed} />
      </Card>
    </Section>
  );
}

/**
 * A bookmark that opens the pull request on the GitHub page you're on in nit, through nit's
 * Mac app (`nit://github.com/…`): where there is no app, there is no row.
 */
function OpenFromGitHub() {
  const scheme = appScheme();
  const link = useRef<HTMLAnchorElement>(null);
  // React refuses to write a `javascript:` address: it is set on the element.
  useEffect(() => {
    if (scheme) link.current?.setAttribute("href", bookmarklet(scheme));
  }, [scheme]);
  if (!scheme) return null;
  return (
    <Row
      label="Open from GitHub"
      doc="Drag to your bookmarks bar. On a pull request, it opens the review in nit."
      find="bookmark bookmarklet deep link nit:// open pull request browser"
    >
      {/* biome-ignore lint/a11y/useValidAnchor: its javascript: address is set above, where React lets it be; clicked here, it says to open a pull request first */}
      <a
        ref={link}
        title="Drag to your bookmarks bar"
        className="inline-flex h-7 shrink-0 cursor-grab items-center rounded-control bg-surface px-2.5 text-body font-medium whitespace-nowrap text-ink shadow-raised transition hover:wash-hover"
      >
        Open in nit
      </a>
    </Row>
  );
}

export function Connections() {
  return (
    <Page title="Connections" about="The account nit reads pull requests with.">
      <GitHub />
    </Page>
  );
}

// ---------- Commands

/** A command, saved to your config file when you leave the field or press Enter. */
function CommandRow({
  name,
  label,
  doc,
  keys,
  setting,
  placeholder,
  editable,
}: {
  name: "checkout" | "editor";
  label: string;
  doc: string;
  keys?: string;
  setting: CommandSetting;
  placeholder: string;
  editable: boolean;
}) {
  const { review } = useSettingsRepo();
  // A command nit refuses: the field goes back to the saved one (a new field, so what was typed
  // goes with it), and the reason stays by the row until a save goes through.
  const [refused, setRefused] = useState<{ why: string; at: number; text: string } | null>(null);
  const save = async (text: string) => {
    try {
      queryClient.setQueryData(
        commandsQuery(review).queryKey,
        await api.saveCommands({ [name]: text || null }, review),
      );
      setRefused(null);
    } catch (e) {
      setRefused({ why: e instanceof Error ? e.message : "nit didn't answer.", at: Date.now(), text });
    }
  };
  // A repo's file or an environment variable can win over yours here: say so, and which.
  const over = setting.effective && setting.effective.run !== (setting.yours ?? "") ? setting.effective : null;
  return (
    <Row
      label={label}
      doc={doc}
      keys={keys}
      configKey={`commands.${name}`}
      failed={
        refused
          ? {
              said: `${refused.text || "Empty"} wasn't saved: ${refused.why.replace(/\.?$/, ".")}`,
              retry: () => void save(refused.text),
            }
          : undefined
      }
      find={`${name} command shell`}
      wide
    >
      <div className="flex min-w-0 items-center gap-2">
        {over ? (
          <Tooltip label={`This repository uses ${over.run} (${over.from})`} side="top">
            <button
              type="button"
              aria-label={`Overridden: this repository uses ${over.run} (${over.from})`}
              className="flex h-5 shrink-0 items-center gap-1.5 rounded-chip px-1.5 text-caption font-medium text-ink-2 ring ring-line"
            >
              <span aria-hidden className="size-1.5 rounded-full bg-orange" />
              repo
            </button>
          </Tooltip>
        ) : null}
        <TextField
          key={refused?.at ?? 0}
          label={`${label} command`}
          value={setting.yours ?? ""}
          placeholder={placeholder}
          onSave={save}
          disabled={!editable}
          mono
        />
      </div>
    </Row>
  );
}

export function Commands() {
  const keybindings = useService(IKeybindingService);
  const { review } = useSettingsRepo();
  const q = useQuery(commandsQuery(review));
  const s: CommandSettings | undefined = q.data;
  return (
    <Page title="Commands" about="Your keys, and the commands nit runs for you.">
      <Section>
        <Card>
          <Row label="Keyboard shortcuts" keys="Mod+/" find="keys hotkeys bindings rebind keyboard">
            {/* The sheet is its own dialog and opens over Settings: Esc there comes back here. */}
            <Button tone="ghost" className="-mr-1.5 pr-1.5" onClick={() => keybindings.openShortcutsSheet(true)}>
              See and change
              <NavArrowRight width={14} height={14} className="text-ink-3" />
            </Button>
          </Row>
        </Card>
      </Section>
      <Section
        title="Your commands"
        action={<RepoPicker />}
        about={
          q.error ? (
            <span className="text-red">{q.error.message}</span>
          ) : !s ? undefined : s.editable ? (
            <>
              Saved to <Cmd>{s.file}</Cmd>
            </>
          ) : (
            <span className="text-orange">
              <Cmd>{s.file}</Cmd> has more than [commands] in it: edit it by hand
            </span>
          )
        }
      >
        {s ? (
          <Card>
            <CommandRow
              name="editor"
              label="Editor"
              keys="o"
              doc="Opens the file you're on, at your line."
              setting={s.editor}
              placeholder="zed {file}:{line}"
              editable={s.editable}
            />
            <CommandRow
              name="checkout"
              label="Checkout"
              doc="Checks out a pull request. $NIT_PR is its number."
              setting={s.checkout}
              placeholder="my-checkout $NIT_PR"
              editable={s.editable}
            />
          </Card>
        ) : q.error ? (
          <Card>
            <Row label="Config file" find="editor checkout">
              <Status tone="bg-red" text="Couldn't be read" onCheck={() => void q.refetch()} />
            </Row>
          </Card>
        ) : (
          <Pending labels={["Editor", "Checkout"]} />
        )}
      </Section>
    </Page>
  );
}

// ---------- Languages

/** The languages nit reads itself, by the names the server gives its grammars, as the docs list them (web/docs/pages/definitions.md). */
const LANGUAGES: Record<string, string> = {
  typescript: "TypeScript",
  tsx: "TSX",
  javascript: "JavaScript",
  python: "Python",
  go: "Go",
  rust: "Rust",
  java: "Java",
  csharp: "C#",
  ruby: "Ruby",
  php: "PHP",
  cpp: "C and C++",
  zig: "Zig",
};

/** The states worth a word beside the dot; off and waiting are said by the switch. */
const SAY = new Set<IntelProvider["state"]>(["not-installed", "starting", "loading", "ready", "restarting", "off"]);

/**
 * Every language server nit can run, one a row: a dot and a word for its state, and a switch.
 * This repository's languages first, then the others. The same states and routes as the popover
 * under the outline, which lists only this repository's.
 */
export function Languages() {
  const clipboard = useService(IClipboardService);
  const { review } = useSettingsRepo();
  const q = useQuery({
    queryKey: ["intel-status", review ?? "", "all"],
    // With no repository, nit's own reading alone, from nit itself.
    queryFn: () => api.intelStatus(undefined, true, review),
    ...LIVE,
    // Asked again while a server is on its way up.
    refetchInterval: (x) => (x.state.data?.providers.some((p) => MOVING.has(p.state)) ? 1500 : false),
  });
  const servers = q.data?.providers.filter((p) => p.source === "lsp");
  const here = servers?.filter((p) => p.inUse !== false) ?? [];
  const others = servers?.filter((p) => p.inUse === false) ?? [];
  // Every language nit reads with no server at all: the whole list, whatever this repository holds.
  const read = q.data?.providers.find((p) => p.source === "tree-sitter")?.languages ?? [];
  const { flipped, failed, flip } = useServerSwitch(q.refetch, review);
  const server = (p: IntelProvider) => (
    <Row
      key={p.id}
      label={p.name}
      meta={p.version ?? undefined}
      error={failed[p.id]}
      doc={[p.program, p.languages.map((l) => `.${l}`).join(" ")].filter(Boolean).join(" · ")}
      find={`lsp server language definition references hover ${p.program ?? ""} ${p.languages.join(" ")}`}
      hint={
        p.state === "off" && p.note ? (
          <span className="text-red">{p.note}</span>
        ) : p.state === "not-installed" && !p.install ? (
          p.note
        ) : undefined
      }
    >
      {/* A server that evaluates the branch's own build files says so before it's on;
                one whose answers the checkout spoils says why. */}
      {p.caution || p.warning ? (
        <Tooltip side="top" label={[p.warning, p.caution].filter(Boolean).join(" ")}>
          <span
            role="img"
            aria-label={[p.warning, p.caution].filter(Boolean).join(" ")}
            className="flex shrink-0 pr-1 text-orange"
          >
            <WarningTriangle width={14} height={14} />
          </span>
        </Tooltip>
      ) : null}
      <span className="flex items-center gap-2 pr-1 text-body text-ink-2">
        {p.state === "disabled" ? null : <Dot state={p.state} />}
        {SAY.has(p.state) ? STATE[p.state] : <span className="sr-only">{STATE[p.state]}</span>}
        {p.forAgent ? (
          <Tooltip side="top" label="Started for the agent's tools in this review. It stays off for the repository.">
            <span className="text-ink-3">for the agent</span>
          </Tooltip>
        ) : null}
      </span>
      {p.state !== "not-installed" ? (
        <Switch
          on={flipped[p.id] ?? p.enabled}
          onChange={(on) => void flip(p, on)}
          label={`${p.name} server for this repository${p.caution ? `. ${p.caution}` : ""}`}
        />
      ) : p.install ? (
        <Tooltip side="top" label={`Copy: ${p.install}`}>
          <button
            type="button"
            aria-label={`Copy the command that installs the ${p.name} server`}
            onClick={() => clipboard.copy(p.install ?? "", "the install command")}
            className="-mr-1.5 flex size-7 items-center justify-center rounded-control text-ink-3 transition active:scale-97 hover:bg-hover hover:text-ink"
          >
            <Download width={14} height={14} />
          </button>
        </Tooltip>
      ) : null}
    </Row>
  );
  return (
    <Page title="Languages" about="The languages nit reads, and the language servers it can ask for exact answers.">
      {read.length ? (
        <Section>
          <Card>
            <Row
              label="nit's own reading"
              doc="An outline, go to definition and references in every one of these, with nothing to install."
              find={`tree-sitter syntax languages supported ${read.map((l) => LANGUAGES[l] ?? l).join(" ")}`}
            >
              <Status tone="bg-green" text="Always on" />
            </Row>
            <div className="flex flex-wrap gap-1.5 px-4 pb-3.5">
              {read
                .map((l) => LANGUAGES[l] ?? l)
                .sort((a, b) => a.localeCompare(b))
                .map((name) => (
                  <Chip key={name}>{name}</Chip>
                ))}
            </div>
          </Card>
        </Section>
      ) : null}
      <Section
        title="Language servers"
        about="Types on hover, implementations and callers. On or off for each repository"
        action={<RepoPicker />}
      >
        {!review ? (
          <Card>
            <Row
              label="No repository yet"
              doc="Language servers are turned on for one repository at a time. Run nit in one, and its servers show here."
              find="lsp server language repository"
            >
              {null}
            </Row>
          </Card>
        ) : servers ? (
          <Card>{here.map(server)}</Card>
        ) : q.isError ? (
          <Card>
            <Row label="Language servers" find="lsp">
              <Status tone="bg-red" text="Couldn't be read" onCheck={() => void q.refetch()} />
            </Row>
          </Card>
        ) : (
          <Pending labels={["TypeScript", "Rust", "Python"]} />
        )}
      </Section>
      {others.length ? (
        <Section
          title="Other language servers"
          about="For languages this repository doesn't have. Turn one on if a review needs it"
        >
          <Card>{others.map(server)}</Card>
        </Section>
      ) : null}
    </Page>
  );
}

// ---------- MCP

/**
 * How each agent is told about nit's server (the command to run once), and how it gets the skills
 * that teach it when to reach for the tools: installed where `nit mcp skill` knows the agent's
 * folder, printed for its own instructions where it doesn't.
 */
const MCP_AGENTS: { value: string; label: string; add: string; skill: string; byHand?: boolean }[] = [
  { value: "claude", label: "Claude Code", add: "claude mcp add nit -- nit mcp", skill: "nit mcp skill" },
  { value: "codex", label: "Codex", add: "codex mcp add nit -- nit mcp", skill: "nit mcp skill" },
  {
    value: "claude-desktop",
    label: "Claude Desktop",
    add: "nit mcp add claude-desktop",
    skill: "nit mcp skill --print",
  },
  { value: "opencode", label: "opencode", add: "nit mcp add opencode", skill: "nit mcp skill" },
  { value: "cursor", label: "Cursor", add: "nit mcp", skill: "nit mcp skill", byHand: true },
  { value: "gemini", label: "Gemini CLI", add: "nit mcp", skill: "nit mcp skill", byHand: true },
  { value: "other", label: "Another agent", add: "nit mcp", skill: "nit mcp skill --print", byHand: true },
];
/** What the tools answer, for a reader who wants all of it. */

/** A command in a field: a click copies it. */
function CopyCommand({ command }: { command: string }) {
  const clipboard = useService(IClipboardService);
  return (
    <Tooltip side="top" label="Copy the command">
      <button
        type="button"
        onClick={() => clipboard.copy(command, "the command")}
        className="group/copy flex h-7 w-full min-w-0 items-center gap-2 rounded-control bg-field px-2 text-left inset-ring inset-ring-line transition hover:bg-hover active:scale-97"
      >
        <span className="min-w-0 flex-1 truncate font-mono text-caption text-ink">{command}</span>
        <Copy width={14} height={14} className="shrink-0 text-ink-3 group-hover/copy:text-ink" />
      </button>
    </Tooltip>
  );
}

/** A setting of what the agent's tools may do on their own: on unless set off. */
function AgentSwitch({
  configKey,
  label,
  doc,
  more,
  find,
}: {
  configKey: string;
  label: string;
  doc: string;
  more?: string;
  find: string;
}) {
  const entry = useEntry(configKey);
  const [flipped, setFlipped] = useState<boolean>();
  const [refused, setRefused] = useState<{ why: string; on: boolean } | null>(null);
  if (!entry) return null;
  const set = async (on: boolean) => {
    setFlipped(on);
    try {
      await api.setConfig(configKey, on);
      setRefused(null);
    } catch (e) {
      setRefused({ why: e instanceof Error ? e.message : "nit didn't answer.", on });
    }
    refreshConfig();
    setFlipped(undefined);
  };
  return (
    <Row
      label={label}
      doc={doc}
      more={more}
      configKey={configKey}
      find={find}
      failed={refused ? switchNotSaved(refused, () => void set(refused.on)) : undefined}
    >
      <Switch on={flipped ?? entry.value !== false} onChange={(on) => void set(on)} label={label} />
    </Row>
  );
}

/** `nit mcp`: nit's code tools for an agent of your own. Pick the agent; it shows the two commands to run. */
export function Mcp() {
  const [agent, setAgent] = useState(MCP_AGENTS[0].value);
  const picked = MCP_AGENTS.find((a) => a.value === agent) ?? MCP_AGENTS[0];
  const find = MCP_AGENTS.map((a) => `${a.label} ${a.add}`).join(" ");
  return (
    <Page
      title="MCP"
      about="nit's code tools for your own coding agent. They only read. Part of nit Pro."
      action={<TrialLink />}
    >
      <Section>
        <Card>
          <Row label="Your agent" find={`mcp server tools add install ${find}`}>
            <Select label="Your agent" value={agent} options={MCP_AGENTS} onChange={setAgent} />
          </Row>
          <Row
            label="Add nit"
            doc={picked.byHand ? "Give your agent this command as an MCP server." : "Run it once."}
            find="mcp server tools add install"
            wide
          >
            <CopyCommand command={picked.add} />
          </Row>
          <Row
            label="Add the skills"
            doc={
              picked.skill.endsWith("--print")
                ? "Prints them, to add to the agent's instructions."
                : "They teach the agent when to use the tools."
            }
            find="mcp skill install instructions"
            wide
          >
            <CopyCommand command={picked.skill} />
          </Row>
        </Card>
      </Section>
      <Section title="The agent may">
        <Card>
          <AgentSwitch
            configKey="ai.start-language-servers"
            label="Start a language server"
            doc="So callers, types and the blast radius are exact."
            more="When the agent asks about a file, nit starts the language server installed for it, for that review. Never one that runs the branch's build files (Rust, Ruby, C#, Zig) or one you added in config.toml: turn those on in Languages."
            find="lsp language server exact callers types typescript go python automatic"
          />
          <AgentSwitch
            configKey="ai.fetch-sources"
            label="Fetch a dependency's source"
            doc="For a package this checkout hasn't installed."
            more="nit clones the package's repository at that version, once, into its own folder. Off, only installed packages are read."
            find="package library source clone node_modules dependency"
          />
          <Row
            label="What the tools answer"
            find="mcp tool review blast_radius checks diff definition references callers search source read"
          >
            <Button tone="ghost" className="-mr-1.5" onClick={() => openDocs("mcp")}>
              Read the docs
            </Button>
          </Row>
        </Card>
      </Section>
    </Page>
  );
}

// ---------- About

/** A config value that is on when it is `true`. */
const isTrue = (v: unknown) => v === true;

/**
 * A switch for a setting of config.toml alone (no preference behind it): it moves at once, and a
 * failure, or the file's answer, puts it where the file has it. `on` reads the file's value.
 */
function ConfigSwitch({
  configKey,
  label,
  doc,
  more,
  find,
  on = isTrue,
  after,
  disabled = false,
}: {
  configKey: string;
  label: string;
  doc: string;
  more?: string;
  find?: string;
  on?: (value: unknown) => boolean;
  /** What else changes with it, once it is saved. */
  after?: () => void;
  /** Shown, but not to be changed now (what it depends on is off). */
  disabled?: boolean;
}) {
  const entry = useEntry(configKey);
  const [flipped, setFlipped] = useState<boolean>();
  const [refused, setRefused] = useState<{ why: string; on: boolean } | null>(null);
  if (!entry) return null;
  const set = async (value: boolean) => {
    setFlipped(value);
    try {
      await api.setConfig(configKey, value);
      setRefused(null);
    } catch (e) {
      setRefused({ why: e instanceof Error ? e.message : "nit didn't answer.", on: value });
    }
    refreshConfig();
    after?.();
    setFlipped(undefined);
  };
  return (
    <Row
      label={label}
      doc={doc}
      more={more}
      configKey={configKey}
      find={find}
      failed={refused ? switchNotSaved(refused, () => void set(refused.on)) : undefined}
    >
      <Switch on={flipped ?? on(entry.value)} onChange={(v) => void set(v)} label={label} disabled={disabled} />
    </Row>
  );
}

/** nit's icon in the menu bar, on a Mac: the server shows and removes it as this changes. */
function MenuBarIcon() {
  if (detectPlatform() !== "mac") return null;
  return (
    <ConfigSwitch
      configKey="appearance.menu-bar"
      label="Menu bar icon"
      doc="While nit's server runs: your reviews and what waits for you, a click away."
      find="status item tray panel mac"
      on={(v) => v !== false}
    />
  );
}

/** Whether nit's server stays up with no review open. */
function KeepRunning() {
  return (
    <ConfigSwitch
      configKey="server.keep-running"
      label="Keep running"
      doc="nit stays in the background with no review open, so its notifications keep coming."
      more="Off, it stops ten minutes after the last review closes."
      find="background daemon server idle quit stay"
      on={(v) => v !== false}
    />
  );
}

/** Whether nit installs a newer release itself. Only a nit that updates itself is asked. */
function AutoInstall() {
  return (
    <ConfigSwitch
      configKey="updates.auto-install"
      label="Install updates automatically"
      doc="A newer nit takes over once no AI job is running."
      more="It is fetched and checked in the background. Your pages load again onto it."
      find="auto update upgrade background unattended"
      after={() => void queryClient.invalidateQueries({ queryKey: aboutQuery.queryKey })}
    />
  );
}

// ---------- Notifications

/** What the system says about nit's notifications, in words, and what you can do about it. */
const REACH = {
  allowed: { tone: "bg-green", mac: "macOS shows them", other: "Your desktop shows them" },
  "not-asked": { tone: "bg-orange", mac: "macOS asks you the first time", other: "Your desktop asks the first time" },
  denied: { tone: "bg-red", mac: "Turned off for nit in System Settings", other: "Turned off for nit" },
  unavailable: {
    tone: "bg-ink-3",
    mac: "nit's app isn't running",
    other: "No notification service on this desktop",
  },
} as const;

/** Whether this browser may show nit's notifications itself, for a tab that is open. */
const browserPermission = () => (typeof Notification === "undefined" ? "unsupported" : Notification.permission);

/** Where nit's notifications show: the system, or, where it can't, this browser for an open tab. */
function NotificationReach() {
  const status = useQuery({ queryKey: ["notifications"], queryFn: api.notifications, refetchInterval: 3000 });
  const [browser, setBrowser] = useState(browserPermission);
  // A test nit couldn't show: said on its row, with Try again.
  const [unshown, setUnshown] = useState(false);
  // What Allow or Open System Settings couldn't do: said on the row, with Try again, while the
  // permission is still the one it was asked from (allowed by hand meanwhile, it no longer stands).
  const [refused, setRefused] = useState<{ said: string; retry: () => void; reach: string } | null>(null);
  const s = status.data;
  if (!s) return null;
  // Returned, so the button shows it under way; a refusal is said here, not dropped by the button.
  const attempt = (work: () => Promise<unknown>, fallback: string): Promise<void> =>
    work().then(
      () => setRefused(null),
      (e) =>
        setRefused({
          said: e instanceof Error && e.message ? e.message : fallback,
          retry: () => void attempt(work, fallback),
          reach: s.reach,
        }),
    );
  const mac = s.os === "macos";
  const said = REACH[s.reach];
  const test = async () => {
    const answer = await api.testNotification().catch(() => null);
    setUnshown(!answer?.shown);
    void status.refetch();
  };
  const action =
    s.reach === "denied" && mac ? (
      <Button
        size="sm"
        onClick={() => attempt(() => api.openSystemNotifications(), "nit couldn't open System Settings.")}
      >
        Open System Settings
      </Button>
    ) : s.reach === "not-asked" ? (
      <Button
        size="sm"
        onClick={() =>
          attempt(() => api.askNotifications().then(() => status.refetch()), "nit couldn't ask for notifications.")
        }
      >
        Allow
      </Button>
    ) : s.reach === "allowed" ? (
      <Button size="sm" onClick={() => test()}>
        Send a test
      </Button>
    ) : null;
  return (
    <>
      <Row
        label={mac ? "On this Mac" : "On this device"}
        doc={
          s.reach === "denied" && mac
            ? "Turn on Allow notifications for nit in System Settings, Notifications."
            : s.reach === "unavailable" && mac
              ? // What isn't running, and how to bring it back: the state alone left nothing to do.
                "nit's menu bar app shows them. To bring it back, run nit stop, then nit."
              : "Shown by the system, with nit's name and icon. A click opens what it is about in nit."
        }
        find="permission system allow os macos linux desktop"
        failed={
          unshown
            ? { said: "The test notification didn't show.", retry: () => void test() }
            : refused?.reach === s.reach
              ? refused
              : undefined
        }
      >
        <span className="flex items-center gap-3">
          <Status tone={said.tone} text={mac ? said.mac : said.other} />
          {action}
        </span>
      </Row>
      {s.reach === "denied" || s.reach === "unavailable" ? (
        <Row
          label="In this browser"
          doc="While the system can't show them, an open nit tab shows them with the browser's own notifications."
          find="browser tab web notification permission"
        >
          {browser === "granted" ? (
            <Status tone="bg-green" text="Allowed" />
          ) : browser === "denied" ? (
            <Status tone="bg-red" text="Blocked in this browser's site settings" />
          ) : browser === "unsupported" ? (
            <Status tone="bg-ink-3" text="This browser has none" />
          ) : (
            <Button
              size="sm"
              onClick={() => void Notification.requestPermission().then(() => setBrowser(browserPermission()))}
            >
              Allow in this browser
            </Button>
          )}
        </Row>
      ) : null}
    </>
  );
}

/**
 * What nit tells you on this device while you are away from it, and how it reaches you: one switch
 * for all of it first, where they show while it's on, then each kind, faded while it's off.
 */
export function Notifications() {
  const enabled = useEntry("notifications.enabled")?.value === true;
  return (
    <Page title="Notifications" about="What nit tells you while you're in another window, and how it reaches you.">
      <Section>
        <Card>
          <ConfigSwitch
            configKey="notifications.enabled"
            label="Show notifications"
            doc="Never while a nit page is the window in front, and each thing only once."
            find="notify alert system banner off"
          />
          {enabled ? <NotificationReach /> : null}
        </Card>
      </Section>
      <Section title="Tell me when" about={enabled ? undefined : "Turn notifications on to choose"}>
        <Card>
          <ConfigSwitch
            configKey="notifications.ai"
            label="AI work ends"
            doc="A co-review, a reading order or applying comments finished, or failed."
            find="co-review apply guide reading order job done failed"
            disabled={!enabled}
          />
          <ConfigSwitch
            configKey="notifications.review-requests"
            label="Someone asks for your review"
            doc="A pull request requests your review. nit looks every minute."
            find="pull request waiting review requested github"
            disabled={!enabled}
          />
          <ConfigSwitch
            configKey="notifications.pull-requests"
            label="Something changes on a pull request you have open"
            doc="Its checks fail, someone comments, or new commits are pushed to it."
            find="checks ci failed comments push commits github"
            disabled={!enabled}
          />
          <ConfigSwitch
            configKey="notifications.updates"
            label="A newer nit is out"
            doc="Once for each release."
            find="update upgrade release version"
            disabled={!enabled}
          />
        </Card>
      </Section>
    </Page>
  );
}

const INSTALLED = {
  brew: "Installed with Homebrew.",
  binary: "Installed with install.sh.",
  source: "Built from source.",
};

/** This nit: its version, a newer one, and whether it starts at login. */
export function About() {
  const q = useQuery(aboutQuery);
  const updates = useService(IUpdateService);
  const updating = useStore((s) => s.updating);
  const updateFailed = useStore((s) => s.updateFailed);
  useUpdateProgress();
  // The switch moves at once; the answer, or a failure, puts it where the server has it.
  const [flipped, setFlipped] = useState<boolean>();
  const [refused, setRefused] = useState<{ why: string; on: boolean } | null>(null);
  const a = q.data;
  const startAtLogin = async (on: boolean) => {
    setFlipped(on);
    try {
      await api.setLoginService(on);
      setRefused(null);
    } catch (e) {
      setRefused({ why: e instanceof Error ? e.message : "nit didn't answer.", on });
    }
    await q.refetch();
    setFlipped(undefined);
  };
  return (
    <Page
      title="About"
      about="This nit, and how it runs on your machine."
      mark={<img src={icon} alt="" width={36} height={36} className="size-9" />}
    >
      <Section>
        {a ? (
          <Card>
            <Row label="Version" doc={INSTALLED[a.install]} find="release build installed">
              <span className="font-mono text-body text-ink tabular-nums">{a.version}</span>
            </Row>
            <Row
              label="Updates"
              doc={
                a.latest && a.install === "source"
                  ? "This nit is built from source: git pull, then mise build."
                  : "nit looks for a newer release every hour, and when it starts."
              }
              find="upgrade newer release latest"
              failed={updateFailed ? { said: updateFailed, retry: () => void updates.startUpdate() } : undefined}
            >
              {updating ? (
                <span className="flex items-center gap-2 text-body text-ink-2 tabular-nums">
                  <Spinner />
                  {stepLabel(updating, a.latest ?? "")}
                </span>
              ) : a.latest && a.install !== "source" ? (
                <span className="flex items-center gap-1.5">
                  <Button tone="ghost" onClick={() => updates.showNotes(a.version, a.latest, true)}>
                    What's new
                  </Button>
                  <Button onClick={() => updates.startUpdate()}>Update to {a.latest}</Button>
                </span>
              ) : a.latest ? (
                <span className="flex items-center gap-2">
                  <Status tone="bg-orange" text={`nit ${a.latest} is out`} />
                  <Button tone="ghost" onClick={() => updates.showNotes(a.version, a.latest, true)}>
                    What's new
                  </Button>
                </span>
              ) : (
                <Status
                  tone={a.checks ? "bg-green" : "bg-ink-3"}
                  text={a.checks ? "Up to date" : "Checks are off"}
                  onCheck={() => api.about(true).then((now) => queryClient.setQueryData(aboutQuery.queryKey, now))}
                />
              )}
            </Row>
            <Row
              label="Release notes"
              doc="What each version of nit brought."
              find="changelog what's new changes history"
            >
              <Button onClick={() => updates.showNotes(null, null)}>What's new</Button>
            </Row>
            {a.install === "binary" ? <AutoInstall /> : null}
            <Row
              label="Start at login"
              doc="nit is there when you log in."
              find="service launch boot background daemon startup"
              failed={refused ? switchNotSaved(refused, () => void startAtLogin(refused.on)) : undefined}
            >
              <Switch on={flipped ?? a.service} onChange={(on) => void startAtLogin(on)} label="Start nit at login" />
            </Row>
            <KeepRunning />
            <MenuBarIcon />
          </Card>
        ) : q.isError ? (
          <Card>
            <Row label="Version" find="release build">
              <Status tone="bg-red" text="Couldn't be read" onCheck={() => void q.refetch()} />
            </Row>
          </Card>
        ) : (
          <Pending labels={["Version", "Updates", "Start at login"]} />
        )}
      </Section>
    </Page>
  );
}

// ---------- nit Pro

export function Pro() {
  return (
    <Page
      title="nit Pro"
      about="The AI features: co-review, questions, reading order, and nit's code tools for your own agent."
      mark={<img src={icon} alt="" width={36} height={36} className="size-9" />}
      action={<TrialLink />}
    >
      <Features />
      <LicenseSettings />
    </Page>
  );
}
