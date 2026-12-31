import type { System } from "./modules/report/report";
import type { Prefs } from "./shared/server/wire";
import type { SavedLayout } from "./shared/services/layout-service";
import type { EditorTheme, SavedTheme } from "./shared/services/theme-service";

// What nit's server writes into the boot script before any of the page's scripts run
// (crates/nit/src/server/page.rs). Each may be missing: a test, or a page served without them.
// Declared in a .ts file, not env.d.ts, so a type that moves fails the type check.
declare global {
  var nitTheme: SavedTheme | null | undefined;
  var nitThemes: EditorTheme[] | undefined;
  var nitFonts: string[] | undefined;
  var nitLayout: Partial<SavedLayout> | null | undefined;
  var nitPrefs: Partial<Prefs> | null | undefined;
  var nitApp: string | null | undefined;
  var nitSystem: System | undefined;
}
