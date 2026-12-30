import { getRouteApi, useNavigate } from "@tanstack/react-router";
import { useEffect, useMemo } from "react";
import { ShortcutsSheet } from "~/modules/commands/ui/ShortcutsSheet";
import { CodeProviders } from "~/modules/diff/ui/pool";
import { noop } from "~/shared/lib/lifecycle";
import { IKeybindingService } from "~/shared/services/keybinding-service";
import { useService } from "~/shared/state/service";
import { type SettingsRepo, SettingsRepoContext } from "./controls/layout";
import { SettingsDialog } from "./Settings";

const route = getRouteApi("/settings");

/**
 * Settings at `/settings`, its own page: from the Launchpad and the menu bar, with no review open.
 * Nearly every setting is nit's own; what one repository decides is shown, with a picker beside
 * it, for the repository the route picked (`router.tsx`).
 */
export function SettingsPage() {
  return (
    <CodeProviders>
      <Settings />
    </CodeProviders>
  );
}

function Settings() {
  const { repos, repo } = route.useLoaderData();
  const { page } = route.useSearch();
  const navigate = useNavigate();
  const keybindings = useService(IKeybindingService);
  useEffect(() => {
    keybindings.loadBindings().catch(noop);
  }, [keybindings]);
  const shown = useMemo<SettingsRepo>(
    () => ({
      review: repo,
      choices: repos,
      choose: (id) => void navigate({ to: "/settings", search: (s) => ({ ...s, repo: id }), replace: true }),
    }),
    [repo, repos, navigate],
  );
  return (
    <SettingsRepoContext value={shown}>
      <SettingsDialog
        standalone={{
          close: () => void navigate({ to: "/" }),
          ...(page !== undefined ? { page } : {}),
          go: (id) => void navigate({ to: "/settings", search: (s) => ({ ...s, page: id }) }),
        }}
      />
      {/* Settings' Keyboard shortcuts link opens it; with no review, nothing else mounts it. */}
      <ShortcutsSheet />
    </SettingsRepoContext>
  );
}
