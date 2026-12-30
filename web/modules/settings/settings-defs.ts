import { DEFAULT_PREFS, type Prefs } from "~/shared/server/wire";
import { ILayoutService } from "~/shared/services/layout-service";
import { IPreferencesService } from "~/shared/services/preferences-service";
import type { ServiceAccessor } from "~/shared/state/service";
import type { State, Style } from "~/shared/state/state";
import type { Option } from "~/ui/Select";

/**
 * Settings as data. A row in Settings is drawn from one of these: its name, what to say about it,
 * its control, its default, and how it reads and writes.
 */

export type Value = string | number | boolean;
export type Control =
  | { type: "segmented"; options: Option[] }
  | { type: "select"; options: Option[] }
  | { type: "switch" }
  | { type: "stepper"; min: number; max: number; step: number; unit: string }
  | { type: "text"; placeholder: string };

export type Def = {
  label: string;
  /** Said in the row's popover, only where the control doesn't say it. */
  doc?: string;
  /** What is too long for that line: said in a popover by the name. */
  more?: string;
  /** The action that changes it in a review, by id: the row shows its key. */
  action?: string;
  /**
   * The setting's key in `~/.config/nit/config.toml`. Where the server lists it, "changed" and
   * "reset" mean the key being in the file; elsewhere they compare with `default`.
   */
  configKey?: string;
  /** Kept in your preferences: a save the server refuses is said by this name. */
  pref?: keyof Prefs;
  /** How a value outside the control's own options reads, when the file holds one. */
  say?: (v: Value) => string;
  /** Words a search finds it by, besides its name. */
  find?: string;
  control: Control;
  default: Value;
  get: (s: State) => Value;
  /** Changes it; handed the services, since a row is data and can't ask for them itself. */
  set: (v: Value, services: ServiceAccessor) => void;
};

/** Saves preferences through the preferences service: each on its own, a refusal said in a toast. */
const savePreferences = (services: ServiceAccessor, patch: Partial<Prefs>) =>
  services.get(IPreferencesService).updatePreferences(patch);

/** A setting kept in your preferences. */
const pref = <K extends keyof Prefs>(
  k: K,
  configKey: string,
  d: Pick<Def, "label" | "doc" | "more" | "action" | "find" | "control">,
): Def => ({
  ...d,
  configKey,
  pref: k,
  default: DEFAULT_PREFS[k],
  get: (s) => s.prefs[k],
  set: (v, services) => savePreferences(services, { [k]: v } as Partial<Prefs>),
});

const options = (...pairs: [value: string, label: string][]) => pairs.map(([value, label]) => ({ value, label }));
const SWITCH = { type: "switch" } as const;

/** The efforts a model can be asked for. Codex has no "max". */
const EFFORTS = options(
  ["default", "Default"],
  ["low", "Low"],
  ["medium", "Medium"],
  ["high", "High"],
  ["xhigh", "Extra high"],
  ["max", "Max"],
);
const CODEX_EFFORTS = EFFORTS.filter((e) => e.value !== "max");

/** How often GitHub can be asked, in seconds; 0 is never. The file takes any number up to 600. */
const POLL = [0, 15, 30, 60, 120, 300, 600];
/** Seconds as the list says them: "Off", "30 s", "2 min". */
export const every = (n: number) => (n === 0 ? "Off" : n % 60 === 0 ? `${n / 60} min` : `${n} s`);

export const SETTINGS = {
  fontSize: pref("fontSize", "appearance.code-size", {
    label: "Code size",
    find: "font text zoom",
    control: { type: "stepper", min: 11, max: 16, step: 0.5, unit: "px" },
  }),
  leftPane: {
    label: "Left pane",
    doc: "The files, and search.",
    action: "sidebar",
    find: "sidebar file tree panel show hide",
    control: SWITCH,
    default: true,
    get: (s) => s.sidebar,
    set: (v, services) => services.get(ILayoutService).keepPanel("files", v === true),
  },
  rightPane: {
    label: "Right pane",
    doc: "The open file's outline.",
    action: "outline",
    find: "sidebar outline panel show hide",
    control: SWITCH,
    default: true,
    get: (s) => s.outlineOpen,
    set: (v, services) => services.get(ILayoutService).keepPanel("outline", v === true),
  },
  focus: pref("focus", "appearance.focus", {
    label: "Open in focus mode",
    doc: "The code alone, with the panes and bars put away.",
    action: "focus",
    find: "minimal zen distraction free full screen",
    control: SWITCH,
  }),
  colorVision: pref("colorVision", "appearance.color-vision", {
    label: "Colour vision",
    doc: "Added, removed and warnings in colours you can tell apart, in any theme.",
    find: "color blind colorblind accessibility a11y protanopia deuteranopia tritanopia daltonism red green blue yellow",
    control: {
      type: "select",
      options: options(["standard", "Standard"], ["red-green", "Red–green"], ["blue-yellow", "Blue–yellow"]),
    },
  }),
  reduceMotion: pref("reduceMotion", "appearance.reduce-motion", {
    label: "Reduce motion",
    doc: "Nothing slides, fades or spins. Always so when your system asks for it.",
    find: "animation transition accessibility a11y still",
    control: SWITCH,
  }),
  layout: {
    label: "Layout",
    configKey: "diff.layout",
    action: "style",
    find: "split unified side by side",
    control: { type: "segmented", options: options(["split", "Split"], ["unified", "Unified"]) },
    default: "split",
    get: (s) => s.style,
    set: (v, services) => services.get(ILayoutService).setDiffStyle(v as Style),
  },
  inlineChanges: pref("inlineChanges", "diff.inline-changes", {
    label: "Inline changes",
    doc: "What a changed line marks inside it: syntax tokens, words or characters.",
    find: "word char syntax highlight",
    control: {
      type: "select",
      options: options(["syntax", "Syntax"], ["word", "Words"], ["char", "Characters"], ["none", "Off"]),
    },
  }),
  indicators: pref("indicators", "diff.line-markers", {
    label: "Line markers",
    find: "gutter bars plus minus indicators",
    control: { type: "segmented", options: options(["bars", "Bars"], ["classic", "+ −"], ["none", "None"]) },
  }),
  wrap: pref("wrap", "appearance.wrap", { label: "Wrap long lines", find: "overflow scroll", control: SWITCH }),
  minimap: pref("minimap", "diff.minimap", {
    label: "Minimap",
    doc: "The whole file beside its diff, with its changes and comments marked. Off, there is a scrollbar.",
    find: "ruler overview scrollbar map marks",
    control: SWITCH,
  }),
  blame: pref("blame", "diff.blame", {
    label: "Inline blame",
    doc: "Who last changed the lines and when, after their code. The pointer on it shows the commit; a click opens it.",
    find: "blame author git annotate who wrote gitlens",
    control: SWITCH,
  }),
  stickyScroll: pref("stickyScroll", "diff.sticky-scroll", {
    label: "Sticky scroll",
    doc: "The function or class you're in stays at the top.",
    find: "pinned header scope function breadcrumb",
    control: SWITCH,
  }),
  reviewer: pref("reviewer", "ai.reviewer", {
    label: "Run AI with",
    doc: "What answers questions, orders the files, co-reviews and applies comments.",
    find: "reviewer provider subscription api key account sign in",
    // Settings draws this one itself: its list also holds the agents found on this machine.
    control: {
      type: "select",
      options: options(
        ["auto", "Default"],
        ["nit", "API key"],
        ["claude", "Claude Code"],
        ["codex", "Codex"],
        ["acp", "Another agent"],
      ),
    },
  }),
  nitModel: pref("nitModel", "ai.nit.model", {
    label: "Model",
    doc: "As the provider names it. Empty is the provider's default on Anthropic; OpenAI and another server need one named.",
    find: "claude opus sonnet haiku gpt qwen llama",
    control: { type: "text", placeholder: "The provider's name for it" },
  }),
  nitUrl: pref("nitUrl", "ai.nit.url", {
    label: "Model server",
    doc: "Any server that speaks OpenAI's chat API.",
    more: "Up to its version: Ollama (http://localhost:11434/v1), LM Studio (http://localhost:1234/v1), OpenRouter (https://openrouter.ai/api/v1).",
    find: "openai compatible url address ollama lm studio openrouter local",
    control: { type: "text", placeholder: "http://localhost:11434/v1" },
  }),
  nitEffort: pref("nitEffort", "ai.nit.effort", {
    label: "Effort",
    doc: "Where the provider has a say. Default is the provider's own.",
    find: "thinking reasoning",
    control: { type: "select", options: EFFORTS },
  }),
  nits: pref("nits", "ai.nits", {
    label: "Nitpicks in co-review",
    doc: "At most two in a review.",
    control: SWITCH,
  }),
  guided: pref("guided", "diff.guide-order", {
    label: "Follow the reading order",
    doc: "Once AI has suggested an order, list the files in it.",
    find: "guide reading order files list sort",
    control: SWITCH,
  }),
  model: pref("model", "ai.claude.model", {
    label: "Model",
    doc: "As Claude Code names it. Default is its own choice.",
    control: { type: "text", placeholder: "default" },
  }),
  effort: pref("effort", "ai.claude.effort", {
    label: "Effort",
    find: "thinking reasoning",
    control: { type: "select", options: EFFORTS },
  }),
  acpCommand: pref("acpCommand", "ai.acp.command", {
    label: "Command",
    doc: "What starts your agent in ACP mode, for one nit doesn't list by name.",
    find: "acp agent client protocol custom",
    control: { type: "text", placeholder: "my-agent --acp" },
  }),
  codexModel: pref("codexModel", "ai.codex.model", {
    label: "Model",
    doc: "A Codex model name. Empty is Codex's own default.",
    control: { type: "text", placeholder: "Default" },
  }),
  codexEffort: pref("codexEffort", "ai.codex.effort", {
    label: "Reasoning",
    find: "effort thinking",
    control: { type: "select", options: CODEX_EFFORTS },
  }),
  pollSeconds: {
    ...pref("pollSeconds", "github.poll-seconds", {
      label: "Check for changes",
      doc: "How often nit asks GitHub for new reviews, comments and checks on the pull request. Off never asks.",
      find: "github poll interval refresh seconds",
      control: { type: "select", options: POLL.map((n) => ({ value: String(n), label: every(n) })) },
    }),
    // The file holds seconds as a number; the list holds them as its options' names.
    get: (s) => String(s.prefs.pollSeconds),
    set: (v, services) => savePreferences(services, { pollSeconds: Number(v) }),
    default: String(DEFAULT_PREFS.pollSeconds),
    say: (v) => every(Number(v)),
  },
  syncViewed: pref("syncViewed", "github.sync-viewed", {
    label: "Sync viewed files",
    doc: "A file you mark viewed is marked on the pull request too, and the other way round. Only you see it.",
    find: "github mark viewed sync checkbox",
    control: SWITCH,
  }),
  securitySeverity: pref("securitySeverity", "security.severity", {
    label: "Show findings from",
    doc: "The least severe finding a scanner shows. GitHub's alerts too.",
    find: "security scanner severity critical high medium low trivy semgrep",
    control: {
      type: "select",
      options: [
        { value: "low", label: "Low" },
        { value: "medium", label: "Medium" },
        { value: "high", label: "High" },
        { value: "critical", label: "Critical" },
      ],
    },
  }),
} satisfies Record<string, Def>;

/** Kinds of change a diff can leave out. `id` names the example drawn for it (SettingsPreview). */
export const NOISE = [
  {
    id: "space",
    key: "hideWhitespace",
    config: "whitespace",
    label: "Whitespace",
    doc: "Indentation and spacing, nothing else.",
  },
  {
    id: "layout",
    key: "hideLayout",
    config: "line-breaks",
    label: "Line breaks",
    doc: "The same code over more or fewer lines.",
  },
  {
    id: "commas",
    key: "hideTrailingCommas",
    config: "trailing-commas",
    label: "Trailing commas",
    doc: "A comma added or dropped as lines moved.",
  },
  {
    id: "imports",
    key: "hideImportOrder",
    config: "import-order",
    label: "Import order",
    doc: "The same imports in another order.",
  },
] as const;

/**
 * Kinds of file the file list sets aside (Settings → Diff, and the file list's Hide menu).
 * `category` is the server's name for the files of that kind; viewed files are yours, not a kind.
 */
export const ASIDE = [
  {
    key: "hideGenerated",
    config: "generated",
    category: "generated",
    label: "Generated files",
    doc: "Lock files, builds and code marked as generated.",
  },
  { key: "hideTests", config: "tests", category: "test", label: "Tests" },
  { key: "hideDocs", config: "docs", category: "docs", label: "Docs" },
  {
    key: "hideViewed",
    config: "viewed",
    label: "Viewed files",
    doc: "A file leaves the list once you mark it viewed.",
  },
] as const;

const hide = (n: { key: keyof Prefs; config: string; label: string; doc?: string }) =>
  pref(n.key, `diff.hide.${n.config}`, {
    label: n.label,
    ...(n.doc !== undefined ? { doc: n.doc } : {}),
    find: "hide leave out noise",
    control: SWITCH,
  });
export const LEAVE_OUT: { id: string; def: Def }[] = NOISE.map((n) => ({ id: n.id, def: hide(n) }));
export const SET_ASIDE: { config: string; def: Def }[] = ASIDE.map((a) => ({ config: a.config, def: hide(a) }));

type ReadingPreset = Pick<Prefs, "inlineChanges" | (typeof NOISE)[number]["key"]>;
const hideAll = (on: boolean) =>
  Object.fromEntries(NOISE.map((n) => [n.key, on])) as Omit<ReadingPreset, "inlineChanges">;

/** Starting points for how the diff reads. Changing any one of their settings after leaves none chosen. */
export const PRESETS: { value: string; label: string; set: ReadingPreset }[] = [
  { value: "everything", label: "Everything", set: { inlineChanges: "syntax", ...hideAll(false) } },
  { value: "focused", label: "Focused", set: { inlineChanges: "syntax", ...hideAll(true) } },
  { value: "plain", label: "As git shows it", set: { inlineChanges: "word", ...hideAll(false) } },
];
export const presetOf = (p: Prefs) =>
  PRESETS.find((x) => (Object.keys(x.set) as (keyof ReadingPreset)[]).every((k) => p[k] === x.set[k]))?.value ??
  "custom";
