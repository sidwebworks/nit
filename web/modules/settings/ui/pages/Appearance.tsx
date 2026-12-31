import type { ColorMode, ColorScheme, ThemeCatalog } from "@pierre/theming";
import { roundFrom } from "~/shared/lib/words";
import { installedFonts } from "~/shared/services/fonts";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { IThemeService, themeNameFor, useTheme } from "~/shared/services/theme-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { NavArrowLeft, NavArrowRight } from "~/ui/icons";
import { Select } from "~/ui/Select";
import { SETTINGS } from "../../settings-defs";
import { Segmented } from "../controls/fields";
import { Card, Example, Page, Row, Section } from "../controls/layout";
import { Setting } from "../controls/Setting";
import { CodeSample } from "../SettingsPreview";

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

const STEP =
  "flex size-6 shrink-0 items-center justify-center rounded-chip text-ink-3 active:scale-97 hover:bg-hover hover:text-ink";

/** A theme for one colour scheme: the list, and arrows to walk it with the example following. */
function ThemeRow({ scheme }: { scheme: ColorScheme }) {
  const themes = useService(IThemeService);
  const t = useTheme();
  const options = themeOptions(themes.catalog, scheme);
  const value = themeNameFor(t, scheme);
  const defaultTheme = scheme === "light" ? themes.catalog.defaultLightThemeName : themes.catalog.defaultDarkThemeName;
  const set = (v: string) => void themes.selectTheme(scheme, v);
  const step = (d: number) => {
    const at = options.findIndex((o) => o.value === value);
    const next = options[roundFrom(options.length, at, d)];
    if (next) set(next.value);
  };
  return (
    <Row
      label={scheme === "light" ? "Light theme" : "Dark theme"}
      configKey={`appearance.${scheme}-theme`}
      find="colour color scheme"
      changed={value !== defaultTheme}
      onReset={() => set(defaultTheme)}
      wide
    >
      {/* One control: the list, with a step either side to walk it while the example follows. */}
      <div className="flex h-7 w-full items-center rounded-control bg-field p-0.5 inset-ring inset-ring-line">
        <button type="button" aria-label="Previous theme" className={STEP} onClick={() => step(-1)}>
          <NavArrowLeft width={14} height={14} />
        </button>
        <Select label={`${scheme} theme`} value={value} options={options} onChange={set} width="h-6! flex-1" bare />
        <button type="button" aria-label="Next theme" className={STEP} onClick={() => step(1)}>
          <NavArrowRight width={14} height={14} />
        </button>
      </div>
    </Row>
  );
}

/** The code font, from the fonts on this machine; Default is nit's mono stack. */
function CodeFontRow() {
  const prefs = useService(IPreferencesService);
  const codeFont = useStore((s) => s.prefs.codeFont);
  const options = [{ value: "", label: "Default" }, ...installedFonts().map((f) => ({ value: f, label: f }))];
  return (
    <Row
      label="Code font"
      configKey="appearance.code-font"
      find="font mono typeface family"
      changed={codeFont !== ""}
      onReset={() => prefs.updatePreferences({ codeFont: "" })}
      wide
    >
      <Select
        label="Code font"
        value={codeFont}
        options={options}
        onChange={(v: string) => prefs.updatePreferences({ codeFont: v })}
        width="w-64"
      />
    </Row>
  );
}

export function Appearance() {
  const themes = useService(IThemeService);
  const t = useTheme();
  return (
    <Page title="Appearance" about="The theme, the size of code, and what a review shows.">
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
          <CodeFontRow />
          <Example>
            <CodeSample />
          </Example>
        </Card>
      </Section>
      <Section title="Easier on you" about="How nit shows things, in any theme">
        <Card>
          <Setting def={SETTINGS.colorVision} />
          <Setting def={SETTINGS.reduceMotion} />
        </Card>
      </Section>
      <Section title="In a review" about="What is there when one opens">
        <Card>
          <Setting def={SETTINGS.leftPane} />
          <Setting def={SETTINGS.rightPane} />
          <Setting def={SETTINGS.focus} />
        </Card>
      </Section>
    </Page>
  );
}
