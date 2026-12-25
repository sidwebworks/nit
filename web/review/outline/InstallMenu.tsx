import { Menu } from "@base-ui/react/menu";
import type { IntelProvider } from "../../platform/api";
import { IClipboardService } from "../../platform/clipboardService";
import { useService } from "../../platform/useService";
import { Copy, Download } from "../../ui/icons";
import { MENU_ITEM, POPUP } from "../../ui/Menu";
import { Tooltip } from "../../ui/Tooltip";

const ICON = "flex size-4 shrink-0 items-center justify-center text-ink-3 [&_svg]:size-3.5";

/**
 * For a language server that isn't installed: its command, to have nit run it or to copy. Nothing
 * for one nit has no command for.
 */
export function InstallMenu({
  server,
  onInstall,
  className,
}: {
  server: IntelProvider;
  onInstall: (server: IntelProvider) => void;
  className: string;
}) {
  const clipboard = useService(IClipboardService);
  const command = server.install;
  if (!command) return null;
  return (
    <Menu.Root>
      <Tooltip side="top" label="Install">
        <Menu.Trigger
          aria-label={`Install the ${server.name} server`}
          className={`flex items-center justify-center rounded-control text-ink-3 outline-none transition active:scale-97 focus-visible:bg-selected focus-visible:text-ink hover:bg-hover hover:text-ink data-popup-open:bg-selected data-popup-open:text-ink ${className}`}
        >
          <Download width={14} height={14} />
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal>
        {/* Over the outline's popover, which it also opens from. */}
        <Menu.Positioner className="z-[60] outline-none" sideOffset={4} align="end" collisionPadding={8}>
          <Menu.Popup className={`${POPUP} max-w-[min(320px,var(--available-width))] min-w-[200px] p-1`}>
            <Menu.Group>
              <Menu.GroupLabel className="px-2 pt-1 pb-1.5 font-mono text-micro text-ink-3 wrap-anywhere">
                {command}
              </Menu.GroupLabel>
              <Menu.Item className={MENU_ITEM} onClick={() => onInstall(server)}>
                <span className={ICON}>
                  <Download />
                </span>
                Install
              </Menu.Item>
              <Menu.Item className={MENU_ITEM} onClick={() => clipboard.copy(command, "the install command")}>
                <span className={ICON}>
                  <Copy />
                </span>
                Copy command
              </Menu.Item>
            </Menu.Group>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
