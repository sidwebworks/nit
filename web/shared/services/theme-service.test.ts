import { expect, test } from "bun:test";
import { fakeToasts } from "./fake-toasts";
import { NotificationService } from "./notification-service";
import { type SavedTheme, ThemeService } from "./theme-service";

// The service waits a frame before turning colour transitions back on.
const wait = (ms = 20) => new Promise((resolve) => setTimeout(resolve, ms));
/** Waits for what the service does in its own time (a theme loads before a save is sent), however busy the machine. */
async function until(done: () => boolean) {
  for (let tries = 0; tries < 300 && !done(); tries++) await wait(10);
}

function fakeRoot() {
  const properties = new Map<string, string>();
  return {
    dataset: {} as Record<string, string>,
    style: {
      colorScheme: "",
      setProperty: (key: string, value: string) => void properties.set(key, value),
      removeProperty: (key: string) => void properties.delete(key),
    },
    offsetWidth: 0,
    properties,
  };
}

function setUp(saved: SavedTheme | null, answer: () => Promise<unknown>) {
  const { manager, titles: toasts } = fakeToasts();
  const root = fakeRoot();
  const sent: SavedTheme[] = [];
  const themes = new ThemeService(
    new NotificationService(manager),
    (theme) => {
      sent.push(theme);
      return answer();
    },
    saved,
    { root: root as never, startViewTransition: () => null, editorTheme: async (name) => ({ name, colors: {} }) },
  );
  return { themes, toasts, root, sent };
}

const DARK: SavedTheme = { mode: "dark", lightThemeName: "pierre-light", darkThemeName: "pierre-dark" };

test("the saved choice is put on the page as it starts", () => {
  const { themes, root } = setUp(DARK, async () => ({}));
  expect(themes.controller.getState().mode).toBe("dark");
  expect(root.dataset["scheme"]).toBe("dark");
  expect(root.style.colorScheme).toBe("dark");
  themes.dispose();
});

test("a refused save puts back the last saved choice and says why", async () => {
  const { themes, toasts, sent } = setUp(DARK, async () => {
    throw new Error("the file is read-only");
  });
  await themes.selectColorMode("light");
  await until(() => toasts.length > 0);
  expect(sent.at(-1)?.mode).toBe("light");
  expect(themes.controller.getState().mode).toBe("dark");
  expect(toasts).toEqual(["Couldn't save the theme"]);
  themes.dispose();
});

test("a theme chosen elsewhere is shown without being saved again", async () => {
  const { themes, sent } = setUp(DARK, async () => ({}));
  await wait(200); // the other scheme's theme preloads, as it has long before in the page
  const before = sent.length;
  themes.applySharedTheme({ ...DARK, mode: "light" });
  await wait();
  expect(themes.controller.getState().mode).toBe("light");
  expect(sent.length).toBe(before);
  themes.dispose();
});

test("your editor's themes are listed by their own names, and one that is gone is nit's own instead", () => {
  const page = globalThis;
  page.nitThemes = [
    { name: "dusk-soft", label: "Dusk (Soft)", scheme: "dark" },
    { name: "vesper", label: "Vesper", scheme: "dark" },
  ];
  const { themes } = setUp({ ...DARK, darkThemeName: "dusk-soft", lightThemeName: "gone" }, async () => ({}));
  page.nitThemes = undefined;
  const dark = themes.catalog.getThemes({ colorScheme: "dark" });
  expect(dark.find((t) => t.name === "dusk-soft")?.displayName).toBe("Dusk (Soft)");
  expect(dark.filter((t) => t.name === "vesper")).toHaveLength(1);
  expect(themes.controller.getState().darkThemeName).toBe("dusk-soft");
  expect(themes.controller.getState().lightThemeName).toBe(themes.catalog.defaultLightThemeName);
  themes.dispose();
});
