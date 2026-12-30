import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { colorUtils, normalizeThemeColors } from "@pierre/theming/color";
import { themes } from "@pierre/theming/themes";
import { toHighlighterTheme } from "./editor-themes";
import { deriveChromeVars } from "./theme-service";
import { ZINC_THEMES } from "./zinc-themes";

const contrastOnPanel = (fg: string, panel: string) => {
  const shown = colorUtils.compositeOverBg(fg, panel) ?? fg;
  return colorUtils.contrastRatio(colorUtils.relativeLuminance(shown) ?? 0, colorUtils.relativeLuminance(panel) ?? 0);
};

// The outline's kind letters must read on the panel: dark navy, dark violet, and light.
for (const name of ["night-owl", "catppuccin-mocha", "github-light", "solarized-light"]) {
  test(`${name}: every symbol kind reads on the outline's panel`, async () => {
    const theme = (await (await themes.getTheme(name))?.load()) as Parameters<typeof deriveChromeVars>[0];
    const colors = normalizeThemeColors(theme).colors ?? {};
    const panel = colors["sideBar.background"] ?? colors["editor.background"] ?? "#000000";
    const vars = deriveChromeVars(theme);
    // A kind the theme has no legible colour for keeps nit's own (tokens.css), which reads.
    for (const kind of ["function", "type", "class", "variable"]) {
      const color = vars[`--symbol-${kind}`];
      if (color) expect(contrastOnPanel(color, panel)).toBeGreaterThanOrEqual(3);
    }
  });
}

const FOR_COLOUR_BLINDNESS = /protanopia|deuteranopia|tritanopia/;

test("a theme never sets green, red or orange, unless it is made for colour blindness", async () => {
  for (const name of await themes.getThemeNames()) {
    const theme = (await (await themes.getTheme(name))?.load()) as Parameters<typeof deriveChromeVars>[0];
    const vars = deriveChromeVars(theme);
    const own = ["--green", "--red", "--orange", "--blue"].filter((mark) => mark in vars);
    if (!FOR_COLOUR_BLINDNESS.test(name)) expect([name, own]).toEqual([name, []]);
    else expect(own).toContain("--green");
  }
});

type Lab = [l: number, a: number, b: number];

const required = (value: string | undefined, name: string): string => {
  if (value === undefined) throw new Error(`missing ${name}`);
  return value;
};

/** A colour of tokens.css ("0.7 0.15 153": lightness, chroma, hue) in the space the page mixes in. */
function toLab(value: string): Lab {
  const [l = 0, c = 0, h = 0] = value.split(" ").map(Number);
  return [l, c * Math.cos((h * Math.PI) / 180), c * Math.sin((h * Math.PI) / 180)];
}

const MATRIX = [
  [1, 0.3963377774, 0.2158037573],
  [1, -0.1055613458, -0.0638541728],
  [1, -0.0894841775, -1.291485548],
];
const LINEAR = [
  [4.0767416621, -3.3077115913, 0.2309699292],
  [-1.2684380046, 2.6097574011, -0.3413193965],
  [-0.0041960863, -0.7034186147, 1.707614701],
];
const times = (matrix: number[][], v: number[]) =>
  matrix.map((row) => row.reduce((sum, n, i) => sum + n * (v[i] ?? 0), 0));

/** As the browser paints it. */
function toHex(lab: Lab) {
  const channel = (v: number) => {
    const x = Math.min(1, Math.max(0, v));
    const shown = x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055;
    return Math.round(255 * shown)
      .toString(16)
      .padStart(2, "0");
  };
  const cones = times(MATRIX, lab).map((v) => v ** 3);
  return `#${times(LINEAR, cones).map(channel).join("")}`;
}

/** How light a grey or near-grey ink is, for mixing: its hue is too faint to matter. */
const inkLab = (ink: string): Lab => [Math.cbrt(colorUtils.relativeLuminance(ink) ?? 0), 0, 0];

/** The marks each colour vision paints on a dark and on a light theme, as tokens.css has them. */
const css = readFileSync(`${import.meta.dir}/../../styles/tokens.css`, "utf8");
const LABELS = [...css.matchAll(/--a-label: (\d+)%/g)].map(([, share]) => Number(share) / 100);
/** A mark as text on its own tint (`--green-ink`). */
const labelOf = (color: Lab, ink: Lab, share: number) =>
  color.map((v, i) => v * share + (ink[i] ?? 0) * (1 - share)) as Lab;
const labelShare = (isDark: boolean) => {
  const share = LABELS[isDark ? 0 : 1];
  if (share === undefined) throw new Error("tokens.css has no --a-label");
  return share;
};
const NAMES = ["green", "red", "orange", "blue"];
const marksIn = (selector: string) => {
  const block = css.slice(css.indexOf(`${selector} {`)).split("}")[0] ?? "";
  return NAMES.map((name): [string, Lab] => [name, toLab(block.match(`--${name}: oklch\\(([^)]+)\\)`)?.[1] ?? "")]);
};
const MARKS = {
  dark: ["", '[data-vision="red-green"]', '[data-vision="blue-yellow"]'].map((v) => marksIn(`:root${v}`)),
  light: ["", '[data-vision="red-green"]', '[data-vision="blue-yellow"]'].map((v) =>
    marksIn(`:root${v}[data-scheme="light"]`),
  ),
};

/** The colour as one with that sight sees it (Machado, Oliveira and Fernandes, 2009, at full strength). */
const SIGHT = {
  deuteranopia: [
    [0.367322, 0.860646, -0.227968],
    [0.280085, 0.672501, 0.047413],
    [-0.01182, 0.04294, 0.968881],
  ],
  protanopia: [
    [0.152286, 1.052583, -0.204868],
    [0.114503, 0.786281, 0.099216],
    [-0.003882, -0.048116, 1.051998],
  ],
  tritanopia: [
    [1.255528, -0.076749, -0.178779],
    [-0.078411, 0.930809, 0.147602],
    [0.004733, 0.691367, 0.3039],
  ],
};
const TO_CONES = [
  [0.4122214708, 0.5363325363, 0.0514459929],
  [0.2119034982, 0.6806995451, 0.1073969566],
  [0.0883024619, 0.2817188376, 0.6299787005],
];
const TO_LAB = [
  [0.2104542553, 0.793617785, -0.0040720468],
  [1.9779984951, -2.428592205, 0.4505937099],
  [0.0259040371, 0.7827717662, -0.808675766],
];
function seen(lab: Lab, sight: number[][]) {
  const linear = times(
    LINEAR,
    times(MATRIX, lab).map((v) => v ** 3),
  ).map((v) => Math.min(1, Math.max(0, v)));
  return times(TO_LAB, times(TO_CONES, times(sight, linear)).map(Math.cbrt));
}
/** How far apart two colours look: 0.02 is the least anyone notices side by side. */
const apart = (a: number[], b: number[]) => Math.hypot(...a.map((v, i) => v - (b[i] ?? 0)));

for (const scheme of ["dark", "light"] as const)
  for (const [sight, set] of [
    ["deuteranopia", 1],
    ["protanopia", 1],
    ["tritanopia", 2],
  ] as const)
    test(`added, removed and a warning look different with ${sight}, in a ${scheme} theme`, () => {
      const marks = MARKS[scheme][set];
      if (!marks) throw new Error(`missing ${scheme} marks at ${set}`);
      const [green, red, orange] = marks.map(([, color]) => seen(color, SIGHT[sight]));
      if (!green || !red || !orange) throw new Error("missing seen colour");
      expect(apart(green, red)).toBeGreaterThan(0.15);
      expect(apart(green, orange)).toBeGreaterThan(0.1);
      expect(apart(red, orange)).toBeGreaterThan(0.1);
    });

// The rules every theme's tokens keep (tokens.css): three tiers of text that stay three, text that
// reads on its tint, and a filled accent that carries its own text.
const blendOver = (panel: string, color: string, share: number) =>
  colorUtils.compositeOverBg(
    `${color}${Math.round(share * 255)
      .toString(16)
      .padStart(2, "0")}`,
    panel,
  ) ?? panel;
const bundled = (await themes.getThemeNames()).filter((name) => !name.startsWith("pierre-"));
const loadTheme = async (name: string) =>
  (ZINC_THEMES.find((theme) => theme.name === name) ?? (await (await themes.getTheme(name))?.load())) as Parameters<
    typeof deriveChromeVars
  >[0];

test("the bundled themes are all here", () => {
  expect(bundled.length).toBeGreaterThan(20);
});

for (const name of [...bundled, ...ZINC_THEMES.map((theme) => theme.name)]) {
  test(`${name}: text tiers, text on tints and the filled accent all read`, async () => {
    const theme = await loadTheme(name);
    const vars = deriveChromeVars(theme);
    const panels = [
      required(vars["--page"], "--page"),
      required(vars["--canvas"], "--canvas"),
      required(vars["--surface"], "--surface"),
    ];
    const weakest = (color: string, on = panels) => Math.min(...on.map((panel) => contrastOnPanel(color, panel)));
    // Black or white is as clear as text gets: a tier that reached it has no further to go.
    const isAtTheLimit = (color: string) => /^#(000000|ffffff)$/i.test(color);

    const quiet = required(vars["--ink-3"], "--ink-3");
    const middle = required(vars["--ink-2"], "--ink-2");
    const strong = required(vars["--ink"], "--ink");
    expect(weakest(quiet)).toBeGreaterThanOrEqual(4);
    if (!isAtTheLimit(middle)) expect(weakest(middle)).toBeGreaterThanOrEqual(weakest(quiet) * 1.3 - 0.01);
    if (!isAtTheLimit(strong)) expect(weakest(strong)).toBeGreaterThanOrEqual(weakest(middle) * 1.3 - 0.01);

    // nit's marks, in every colour vision, and their text on their own tint.
    const own = FOR_COLOUR_BLINDNESS.test(name);
    const isDark = colorUtils.isDarkSurface(required(vars["--page"], "--page"));
    for (const [vision, marks] of MARKS[isDark ? "dark" : "light"].entries())
      for (const [kind, lab] of own ? [] : marks) {
        const color = toHex(lab);
        const ink = toHex(labelOf(lab, inkLab(strong), labelShare(isDark)));
        const tints = panels.map((panel) => blendOver(panel, color, 0.16));
        expect([vision, kind, weakest(color) >= 3, weakest(ink, tints) >= 4.5]).toEqual([vision, kind, true, true]);
      }

    const accent = vars["--accent"];
    const accentInk = vars["--accent-ink"];
    // Without one, nit's own token stands.
    if (accent && accentInk && !isAtTheLimit(accentInk) && accentInk !== strong) {
      const tints = panels.map((panel) => blendOver(panel, accent, 0.16));
      expect(weakest(accentInk, tints)).toBeGreaterThanOrEqual(4.5);
    }
    const accentSolid = vars["--accent-solid"];
    if (accentSolid)
      expect(contrastOnPanel(required(vars["--on-accent"], "--on-accent"), accentSolid)).toBeGreaterThanOrEqual(4.5);
  });
}

/** How much of its mark is behind the code: none, on a changed line, on a changed word (code.css). */
const WASHES = [0, 0.1, 0.33];

for (const theme of ZINC_THEMES)
  test(`${theme.displayName}: every part of code reads, on a plain line and on an added or removed one`, () => {
    const { style } = toHighlighterTheme(theme);
    const marks = MARKS[theme.type][0];
    if (!marks) throw new Error(`missing ${theme.type} marks`);
    const first = marks[0];
    const second = marks[1];
    if (!first || !second) throw new Error("missing mark colour");
    const [, green] = first;
    const [, red] = second;
    const lines = [green, red].flatMap((mark) =>
      WASHES.map((share) => blendOver(String(style.background), toHex(mark), share)),
    );
    const plain = lines[0];
    if (!plain) throw new Error("missing plain line");
    for (const [part, { color }] of Object.entries(style.syntax)) {
      expect([part, contrastOnPanel(color, plain) >= 4.5]).toEqual([part, true]);
      expect([part, lines.every((line) => contrastOnPanel(color, line) >= 3)]).toEqual([part, true]);
    }
  });
