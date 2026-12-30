import {
  type ColorMode,
  type ColorScheme,
  createThemeCatalog,
  createThemeController,
  type ThemeCatalog,
  type ThemeController,
  type ThemeLike,
  type ThemeSelection,
} from "@pierre/theming";
import { colorUtils, normalizeThemeColors } from "@pierre/theming/color";
import { useThemeController } from "@pierre/theming/react";
import { themes } from "@pierre/theming/themes";
import { flushSync } from "react-dom";
import { scheduleAtNextFrame } from "../lib/async";
import { isMotionReduced } from "../lib/event";
import { Disposable, noop, toDisposable } from "../lib/lifecycle";
import { reasonOf } from "../server/answers";
import { createServiceId, useService } from "../state/service";
import type { INotificationService } from "./notification-service";
import { ZINC_THEMES } from "./zinc-themes";

/**
 * Themes come from Pierre's theming kit: every Pierre and Shiki theme (Night Owl, GitHub, …),
 * a light and a dark pick, and a mode. The code takes the theme's syntax colours; the app's
 * surfaces are derived from its editor colours. nit's own Zinc Dark and Zinc Light are the defaults;
 * Pierre Dark and Light keep nit's own tuned tokens. The choice is saved in nit's database, not the browser, so every review shares it.
 */
export interface IThemeService {
  /** Pierre's controller: `useTheme` reads it. */
  readonly controller: ThemeController;
  readonly catalog: ThemeCatalog;
  selectTheme(scheme: ColorScheme, name: string): Promise<void>;
  selectColorMode(mode: ColorMode): Promise<void>;
  /** A theme chosen in another tab or another repo's nit: switch to it, without saving it again. */
  applySharedTheme(value: unknown): void;
}

export const IThemeService = createServiceId<IThemeService>("themeService");

/** A theme's derived surface colours, kept with the choice so the next load paints them before any script. */
type ChromeVars = { name: string; values: Record<string, string> } | null;
export type SavedTheme = ThemeSelection & { vars?: Partial<Record<ColorScheme, ChromeVars>> };

/** A theme your editor has installed, as nit lists it (`themes.rs`): read from its extension, never copied. */
export type EditorTheme = { name: string; label: string; scheme: ColorScheme };

/** They come with the page (`page.rs`), so the one you use is known before anything is drawn. */
export const editorThemes = (): EditorTheme[] => globalThis.nitThemes ?? [];

/** What the service needs from the page, so a test can give its own. */
export type ThemeEnvironment = {
  root: Pick<HTMLElement, "dataset" | "style" | "offsetWidth">;
  /** Runs `update` in a view transition and says when it's done; null where the browser has none or motion is reduced. */
  startViewTransition(update: () => void): { finished: Promise<unknown> } | null;
  /** Reads a theme of your editor's (editor-themes.ts). */
  editorTheme(name: string): Promise<ThemeLike>;
};

export const browserThemeEnvironment = (editorTheme: ThemeEnvironment["editorTheme"]): ThemeEnvironment => ({
  editorTheme,
  root: document.documentElement,
  startViewTransition: (update) =>
    typeof document.startViewTransition === "function" && !isMotionReduced()
      ? document.startViewTransition(update)
      : null,
});

/** nit's own tuned tokens: no derived colours for these. */
const NATIVE_THEMES = new Set(["pierre-dark", "pierre-light"]);
const SCHEMES = ["light", "dark"] as const;

export const themeNameFor = (selection: ThemeSelection, scheme: ColorScheme) =>
  scheme === "dark" ? selection.darkThemeName : selection.lightThemeName;

const toSelection = ({ mode, lightThemeName, darkThemeName }: ThemeSelection): ThemeSelection => ({
  mode,
  lightThemeName,
  darkThemeName,
});

/** The text contrast a colour needs on a surface to read (WCAG's for large and bold text). */
const MIN_LEGIBLE_RATIO = 3;

/**
 * The first colour that reads on every one of these surfaces, as it shows there: a translucent one
 * is laid over the first surface and used opaque. None legible is undefined.
 */
function legibleOn(candidates: (string | undefined)[], surfaces: string[]) {
  for (const candidate of candidates) {
    if (!candidate) continue;
    const shown = colorUtils.compositeOverBg(candidate, surfaces[0]) ?? candidate;
    const shownLuminance = colorUtils.relativeLuminance(shown);
    if (shownLuminance == null) continue;
    const isLegible = surfaces.every((surface) => {
      const surfaceLuminance = colorUtils.relativeLuminance(
        colorUtils.compositeOverBg(surface, surfaces[0]) ?? surface,
      );
      return (
        surfaceLuminance == null || colorUtils.contrastRatio(shownLuminance, surfaceLuminance) >= MIN_LEGIBLE_RATIO
      );
    });
    if (isLegible) return shown;
  }
  return undefined;
}

const luminance = (color: string) => colorUtils.relativeLuminance(color) ?? 0;
const contrast = (a: string, b: string) => colorUtils.contrastRatio(luminance(a), luminance(b));
/** Six-digit hex of an opaque colour. */
const hex = (color: string) => colorUtils.compositeOverBg(color, "#000000") ?? color;
/** `color` with a `share` (0 to 1) of `toward` laid over it. */
function blend(color: string, toward: string, share: number) {
  const alpha = Math.round(share * 255)
    .toString(16)
    .padStart(2, "0");
  return colorUtils.compositeOverBg(`${hex(toward)}${alpha}`, color) ?? color;
}
/** `color`, moved toward `toward` only as far as it takes to reach `min`:1 on every surface. */
function until(color: string, toward: string, surfaces: string[], min: number) {
  for (let share = 0; share < 1; share += 0.05) {
    const next = share ? blend(color, toward, share) : color;
    if (surfaces.every((surface) => contrast(next, surface) >= min)) return next;
  }
  return hex(toward);
}
const weakestOn = (color: string, surfaces: string[]) => Math.min(...surfaces.map((s) => contrast(color, s)));

/** The quietest text reads at this on every panel; each tier above is this much clearer than the one below. */
const QUIET_TEXT_RATIO = 4;
const TIER_STEP = 1.3;
const FOR_COLOUR_BLINDNESS = /protanopia|deuteranopia|tritanopia/;

/** Text on a tint or a filled accent. */
const LABEL_RATIO = 4.5;
/** A tint is this share of its colour over the surface (tokens.css). */
const TINT_SHARE = 0.16;

/**
 * nit's surface, text and colour tokens from a theme's editor colours (the approach diffshub uses).
 * Hover, selected, lines and fields are not here: they are washes over whatever is behind them
 * (tokens.css), so they show on every one of these surfaces.
 */
export function deriveChromeVars(theme: ThemeLike): Record<string, string> {
  const c = normalizeThemeColors(theme).colors ?? {};
  const raw = theme.colors ?? {};
  const bg = hex(c["editor.background"] ?? theme.bg ?? "#000");
  const sideBar = hex(colorUtils.compositeOverBg(c["sideBar.background"] ?? bg, bg) ?? bg);
  // A side bar of the other scheme (Slack Ochin's is dark beside a white editor) can't share one
  // text colour with the code: nit's panels then take the editor's side.
  const side = colorUtils.isDarkSurface(sideBar) === colorUtils.isDarkSurface(bg) ? sideBar : bg;
  // The editor's text before the side bar's: a theme may keep its side bar soft (Night Owl's
  // is 6.8:1), and nit's text and icons can be no clearer than this colour.
  const fg = hex(
    colorUtils.pickReadableForeground(side, [raw["editor.foreground"], theme.fg, raw["sideBar.foreground"]]) ?? "#888",
  );
  const strongest = colorUtils.isDarkSurface(bg) ? "#ffffff" : "#000000";
  const canvas = colorUtils.surfacesMatch(side, bg) ? blend(bg, fg, 0.03) : side;
  const surface = blend(bg, fg, 0.06);
  const panels = [bg, canvas, surface];
  // Three tiers of text that stay three: the quiet one reads on every panel, and each tier above
  // is clearly stronger. A theme whose own text is soft (Solarized's is 3.6:1 on its side bar)
  // gets the tiers built upward from it, in its own hue; its code keeps the theme's colour.
  const quiet = until(hex(colorUtils.deriveMutedFg(fg, bg)), strongest, panels, QUIET_TEXT_RATIO);
  const middle = until(blend(fg, quiet, 0.5), strongest, panels, weakestOn(quiet, panels) * TIER_STEP);
  const ink = until(fg, strongest, panels, weakestOn(middle, panels) * TIER_STEP);
  const tintsOf = (color: string) => panels.map((panel) => blend(panel, color, TINT_SHARE));
  const out: Record<string, string> = {
    "--page": bg,
    "--canvas": canvas,
    "--surface": surface,
    // What floats: a step above a card in a dark theme, the page itself in a light one.
    "--overlay": colorUtils.isDarkSurface(bg) ? blend(bg, fg, 0.1) : bg,
    "--ink": ink,
    "--ink-2": middle,
    "--ink-3": quiet,
  };
  // Focus borders are often too dark to read (Night Owl's is navy); take the theme's first
  // accent-like colour that is legible on the editor background.
  const picked = colorUtils.pickReadableForeground(bg, [
    c["list.focusOutline"],
    c["focusBorder"],
    c["textLink.foreground"],
    c["button.background"],
    c["terminal.ansiBlue"],
  ]);
  // Used opaque, like the git colours below: Night Owl's focus outline is its purple at 80%.
  const accent = picked ? hex(/^#[0-9a-f]{8}$/i.test(picked) ? picked.slice(0, 7) : picked) : undefined;
  if (accent) {
    // A filled accent carries white where white reads on it, dark text where the accent is
    // light (Nord's), and otherwise deepens until white reads.
    const isLight = contrast("#ffffff", accent) < LABEL_RATIO && contrast("#000000", accent) >= 7;
    const solid = isLight ? accent : until(accent, "#000000", ["#ffffff"], LABEL_RATIO);
    Object.assign(out, {
      "--accent": accent,
      "--accent-ink": until(accent, ink, tintsOf(accent), LABEL_RATIO),
      "--accent-solid": solid,
      "--on-accent": isLight ? "#0b0d12" : "#ffffff",
    });
  }
  // Green, red and orange say the same thing in every theme, so they are nit's (tokens.css), whose
  // text on a tint follows them. A theme made for colour blindness brings the pair its reader can
  // tell apart.
  if (FOR_COLOUR_BLINDNESS.test(theme.name ?? ""))
    for (const [name, key] of [
      ["green", "added"],
      ["red", "deleted"],
      ["orange", "modified"],
    ]) {
      const color = legibleOn([c[`gitDecoration.${key}ResourceForeground`]], [bg, side]);
      if (color) out[`--${name}`] = color;
    }
  // The outline's symbol kinds, as a theme's own symbol icons colour them where it has them, else
  // its git and terminal colours: the first that reads on the side panel; none keeps nit's own.
  // (Never a terminal's "bright" colours: Solarized's are its grey base tones.)
  const onSide = (candidates: (string | undefined)[]) => legibleOn(candidates, [side]);
  for (const [name, candidates] of [
    ["function", [c["symbolIcon.functionForeground"], c["symbolIcon.methodForeground"], c["terminal.ansiMagenta"]]],
    [
      "type",
      [c["symbolIcon.interfaceForeground"], c["symbolIcon.typeParameterForeground"], accent, c["terminal.ansiBlue"]],
    ],
    [
      "class",
      [c["symbolIcon.classForeground"], c["gitDecoration.modifiedResourceForeground"], c["terminal.ansiYellow"]],
    ],
    [
      "variable",
      [c["symbolIcon.variableForeground"], c["gitDecoration.addedResourceForeground"], c["terminal.ansiGreen"]],
    ],
  ] as const) {
    const color = onSide([...candidates]);
    if (color) out[`--symbol-${name}`] = color;
  }
  return out;
}

export class ThemeService extends Disposable implements IThemeService {
  /** Your editor's own first: you put them there. One nit has as well is nit's. */
  readonly catalog = createThemeCatalog<ThemeLike>({
    themes: [
      ...editorThemes()
        .filter(({ name }) => !themes.hasTheme(name) && !ZINC_THEMES.some((own) => own.name === name))
        .map(({ name, label, scheme }) => ({
          name,
          displayName: label,
          colorScheme: scheme,
          collection: "editor",
          load: () => this.environment.editorTheme(name),
        })),
      ...ZINC_THEMES.map((theme) => ({
        name: theme.name,
        displayName: theme.displayName,
        colorScheme: theme.type,
        collection: "nit",
        load: async () => theme,
      })),
      themes,
    ],
    defaultLightThemeName: "zinc-light",
    defaultDarkThemeName: "zinc-dark",
  });
  readonly controller: ThemeController;

  private readonly chromeVarsByScheme: Partial<Record<ColorScheme, ChromeVars>>;
  /** Set while a theme from elsewhere is applied: it's already saved, that's how it got here. */
  private isApplyingShared = false;
  /** The selection nit last took, put back when a save is refused. */
  private lastSavedSelection: ThemeSelection;
  /** Counts saves, so only the newest one's answer decides. */
  private saveCount = 0;
  /** The page properties this service set last, cleared before the next set. */
  private appliedProperties: string[] = [];

  constructor(
    private readonly notifications: INotificationService,
    private readonly saveTheme: (theme: SavedTheme) => Promise<unknown>,
    private readonly saved: SavedTheme | null,
    private readonly environment: ThemeEnvironment,
  ) {
    super();
    this.chromeVarsByScheme = { ...saved?.vars };
    this.controller = createThemeController({
      catalog: this.catalog,
      defaultMode: "system",
      preloadInactive: true, // switching light/dark is instant
      persistence: {
        load: () => (saved ? this.known(toSelection(saved)) : null),
        save: (selection) => this.persist(selection),
      },
    });
    this.register(toDisposable(() => this.controller.destroy()));
    this.lastSavedSelection = toSelection(this.controller.getState());
    this.applyToPage();
    this.register(toDisposable(this.controller.subscribe(() => this.applyToPage())));
  }

  selectTheme(scheme: ColorScheme, name: string) {
    return this.switchTheme(() => this.controller.setThemeNameForScheme(scheme, name), name);
  }

  selectColorMode(mode: ColorMode) {
    return this.switchTheme(() => this.controller.setColorMode(mode));
  }

  applySharedTheme(value: unknown) {
    const given = value as Partial<ThemeSelection> | null;
    if (!given?.mode || !given.lightThemeName || !given.darkThemeName) return;
    const next = this.known(given as ThemeSelection);
    const now = this.controller.getState();
    if (
      now.mode === next.mode &&
      now.lightThemeName === next.lightThemeName &&
      now.darkThemeName === next.darkThemeName
    )
      return;
    const { mode, lightThemeName, darkThemeName } = next;
    const themeToLoad = themeNameFor({ mode, lightThemeName, darkThemeName }, now.resolvedColorScheme);
    void this.switchTheme(() => {
      this.isApplyingShared = true;
      try {
        if (now.mode !== mode) this.controller.setColorMode(mode);
        if (now.lightThemeName !== lightThemeName) this.controller.setThemeNameForScheme("light", lightThemeName);
        if (now.darkThemeName !== darkThemeName) this.controller.setThemeNameForScheme("dark", darkThemeName);
      } finally {
        this.isApplyingShared = false;
      }
    }, themeToLoad);
  }

  /** A theme that is gone (its extension was removed) or misspelled in config.toml is nit's own instead. */
  private known(selection: ThemeSelection): ThemeSelection {
    const { defaultLightThemeName, defaultDarkThemeName } = this.catalog;
    return {
      mode: selection.mode,
      lightThemeName: this.catalog.hasTheme(selection.lightThemeName)
        ? selection.lightThemeName
        : defaultLightThemeName,
      darkThemeName: this.catalog.hasTheme(selection.darkThemeName) ? selection.darkThemeName : defaultDarkThemeName,
    };
  }

  /**
   * Saves the choice. A save nit refuses puts back the selection it last took, without saving that
   * again, and says why in a toast.
   */
  private persist(state: ThemeSelection) {
    if (this.isApplyingShared) return;
    const selection = toSelection(state);
    const saveNumber = ++this.saveCount;
    this.saveTheme({ ...selection, vars: this.chromeVarsByScheme }).then(
      () => {
        this.lastSavedSelection = selection;
      },
      (error) => {
        if (saveNumber !== this.saveCount) return; // a newer choice is on its way; its answer decides
        const reason = reasonOf(error, "nit didn't take that theme.");
        this.applySharedTheme(this.lastSavedSelection);
        this.notifications.error("Couldn't save the theme", { why: reason });
      },
    );
  }

  /**
   * Changes the theme in one step: a newly picked theme loads first, then the whole page switches
   * at once, crossfaded where the browser has view transitions. Colour transitions are off for
   * that frame, so no control fades on its own schedule while the rest snaps.
   */
  private async switchTheme(change: () => void, themeToLoad?: string) {
    if (themeToLoad) await this.controller.resolver.resolveTheme(themeToLoad).catch(noop);
    const root = this.environment.root;
    const update = () => {
      root.dataset["themeSwitch"] = "";
      flushSync(change); // React's part of the page changes inside this frame too
      void root.offsetWidth; // the new colours apply while transitions are still off
      scheduleAtNextFrame(() => scheduleAtNextFrame(() => delete root.dataset["themeSwitch"]));
    };
    const transition = this.environment.startViewTransition(update);
    if (!transition) return update();
    await transition.finished.catch(noop);
  }

  private applyToPage() {
    const state = this.controller.getState();
    const root = this.environment.root;
    root.dataset["scheme"] = state.resolvedColorScheme;
    root.style.colorScheme = state.resolvedColorScheme;

    // Remember the derived colours of both picks so the next load paints them before any JS.
    let isChanged = false;
    for (const scheme of SCHEMES) {
      const name = themeNameFor(state, scheme);
      const resolved = this.controller.resolver.getResolvedTheme(name);
      if (!NATIVE_THEMES.has(name) && !resolved) continue; // still loading: keep what's showing
      const next: ChromeVars =
        NATIVE_THEMES.has(name) || !resolved ? null : { name, values: deriveChromeVars(resolved) };
      if (JSON.stringify(next) !== JSON.stringify(this.chromeVarsByScheme[scheme] ?? null)) {
        this.chromeVarsByScheme[scheme] = next;
        isChanged = true;
      }
    }

    const active = this.chromeVarsByScheme[state.resolvedColorScheme];
    const values = active && active.name === themeNameFor(state, state.resolvedColorScheme) ? active.values : null;
    // The boot script may have set properties too; clear every token this service can set.
    for (const key of new Set([
      ...this.appliedProperties,
      ...Object.keys(values ?? {}),
      ...Object.keys(this.saved?.vars?.dark?.values ?? {}),
      ...Object.keys(this.saved?.vars?.light?.values ?? {}),
    ]))
      root.style.removeProperty(key);
    this.appliedProperties = [];
    for (const [key, value] of Object.entries(values ?? {})) {
      root.style.setProperty(key, value);
      this.appliedProperties.push(key);
    }
    if (isChanged) this.persist(state);
  }
}

/** The theme as it stands, re-read whenever it changes. */
export const useTheme = () => useThemeController(useService(IThemeService).controller);
