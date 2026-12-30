import { type FileDiffMetadata, parsePatchFiles } from "@pierre/diffs";
import { FileDiff } from "@pierre/diffs/react";
import { DIFF_CSS } from "~/modules/diff/code-view";
import { CodeBlock, HIGHLIGHTER } from "~/modules/highlight/ui/CodeBlock";
import { lineDiffOf, withTokenDiff } from "~/modules/review/lines";
import type { TokenDiff } from "~/shared/server/code";
import { useTheme } from "~/shared/services/theme-service";
import { useStore } from "~/shared/state/state";

/**
 * The examples in Settings: small changes drawn by the diff itself (the same renderer, theme, size
 * and options as a review), and a code sample in the chosen theme and size. The two previews sit
 * at the foot of the card whose rows change them; a kind of change the diff can leave out shows
 * its example in the row's popover.
 */

type Sample = {
  id: string;
  hunk: string;
  /** What "Syntax" marks inside the changed lines, as the server would say it. */
  tokens?: TokenDiff;
};

const SAMPLES: Sample[] = [
  {
    id: "change",
    // Short lines: split view halves the room, and the sample has to fit a narrow window.
    hunk: `@@ -1,3 +1,6 @@
 const tax = 0.2;
-const net = sum(a);
+const net = sum(
+  a,
+  { round: true },
+);
 export { net };`,
    tokens: { additions: { 3: [[3, 1]], 4: [[2, 16]] }, deletions: {}, noise: [], moves: [] },
  },
  {
    id: "imports",
    hunk: `@@ -1,2 +1,2 @@
-import { tax } from "./tax";
 import { sum } from "./sum";
+import { tax } from "./tax";`,
  },
  {
    id: "space",
    hunk: `@@ -1,3 +1,3 @@
 function total() {
-    return sum(items);
+  return sum(items);
 }`,
  },
  {
    id: "layout",
    hunk: `@@ -1 +1,2 @@
-const done = paid && shipped;
+const done =
+  paid && shipped;`,
  },
  {
    id: "commas",
    hunk: `@@ -1 +1,3 @@
-notify(user, total);
+notify(
+  user, total,
+);`,
  },
];

// Parsed the first time Settings opens, then kept: the samples never change.
const parsed = new Map<string, FileDiffMetadata>();
function fileOf(s: Sample) {
  let file = parsed.get(s.id);
  if (!file) {
    const name = `${s.id}.ts`;
    const patch = `diff --git a/${name} b/${name}\n--- a/${name}\n+++ b/${name}\n${s.hunk}\n`;
    const loaded = parsePatchFiles(patch, { cacheKeyPrefix: `settings-${s.id}` })[0]?.files[0];
    if (!loaded) throw new Error(`Couldn't parse the sample diff for ${s.id}.`);
    file = loaded;
    parsed.set(s.id, file);
  }
  return file;
}

type Options = NonNullable<Parameters<typeof FileDiff>[0]["options"]>;

/** The diff options of a review, with the settings as they are now. */
function useDiffOptions(): Options {
  const prefs = useStore((s) => s.prefs);
  const style = useStore((s) => s.style);
  const { darkThemeName: dark, lightThemeName: light, resolvedColorScheme: scheme } = useTheme();
  return {
    theme: { dark, light },
    themeType: scheme,
    diffStyle: style,
    preferredHighlighter: HIGHLIGHTER,
    diffIndicators: prefs.indicators,
    lineDiffType: lineDiffOf(prefs.inlineChanges),
    overflow: prefs.wrap ? "wrap" : "scroll",
    disableFileHeader: true,
    unsafeCSS: DIFF_CSS,
  };
}

const FRAME = "overflow-hidden rounded-control bg-page inset-ring inset-ring-line";

function Sample({ id, unified = false }: { id: string; unified?: boolean }) {
  const now = useDiffOptions();
  const options = unified ? { ...now, diffStyle: "unified" as const } : now;
  const syntax = useStore((s) => s.prefs.inlineChanges === "syntax");
  const sample = SAMPLES.find((x) => x.id === id) as Sample;
  const file = fileOf(sample);
  return <FileDiff fileDiff={syntax && sample.tokens ? withTokenDiff(file, sample.tokens) : file} options={options} />;
}

/** A real change, drawn with the diff settings as they are now: layout, markers, inline changes, wrap. */
export function ChangeSample() {
  return (
    <div className={FRAME}>
      <Sample id="change" />
    </div>
  );
}

/** One kind of change a diff can leave out; `out` dims it, as the diff then no longer shows it. */
export function NoiseSample({ id, out }: { id: string; out: boolean }) {
  return (
    <div className={`${FRAME} transition-opacity duration-150 ${out ? "opacity-35" : ""}`}>
      {/* Unified whatever the layout: a popover is too narrow for two columns. */}
      <Sample id={id} unified />
    </div>
  );
}

// Short lines: the sample has to fit at the largest code size.
const CODE = `type Review = {
  files: number;
  viewed: number;
};

// The share of files viewed.
function progress(r: Review) {
  const share = r.viewed / r.files;
  return Math.round(share * 100);
}`;

/** Code in the chosen theme at the chosen size. */
export function CodeSample() {
  return (
    <div className={`settings-code px-3.5 py-3 ${FRAME}`}>
      <CodeBlock source={CODE} lang="typescript" />
    </div>
  );
}
