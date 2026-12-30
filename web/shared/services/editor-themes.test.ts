import { expect, test } from "bun:test";
import { toHighlighterTheme } from "./editor-themes";

test("an editor's theme colours each part of code by the rule that says the most about it", () => {
  const { appearance, style } = toHighlighterTheme({
    name: "dusk",
    type: "dark",
    colors: { "editor.background": "#101010", "editor.foreground": "#eeeeee" },
    tokenColors: [
      { settings: { foreground: "#000001" } },
      { scope: "string, comment", settings: { foreground: "#00aa00" } },
      { scope: ["constant.character.escape"], settings: { foreground: "#aa00aa" } },
      { scope: "source.css comment", settings: { foreground: "#000002" } },
      { scope: "keyword", settings: { foreground: "#aa0000" } },
      { scope: "keyword", settings: { foreground: "#bb0000" } },
      { scope: "storage", settings: { foreground: "#000003" } },
    ],
  });
  expect(appearance).toBe("dark");
  expect([style.background, style.text]).toEqual(["#101010", "#eeeeee"]);
  expect(style.syntax["string.regex"]).toEqual({ color: "#00aa00" });
  expect(style.syntax["string.escape"]).toEqual({ color: "#aa00aa" });
  expect(style.syntax["comment"]).toEqual({ color: "#00aa00" });
  expect(style.syntax["keyword"]).toEqual({ color: "#bb0000" });
  // No rule says anything of a tag: it is the plain text's colour.
  expect(style.syntax["tag"]).toBeUndefined();
});
