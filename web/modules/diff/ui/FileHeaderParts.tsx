import { Menu } from "@base-ui/react/menu";
import type { FileDiffMetadata } from "@pierre/diffs";
import { IDraftsService } from "~/modules/comments/drafts-service";
import { revealOpenFile } from "~/modules/files/reveal";
import { type MenuAction, pathActions } from "~/modules/files/ui/file-menu";
import { changeAt, rows } from "~/modules/review/lines";
import { IReviewService } from "~/modules/review/review-service";
import { useService, useServices } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { IconButton } from "~/ui/Button";
import {
  ChatPlusIn,
  Check,
  CompressLines,
  Crosshair,
  ExpandLines,
  More,
  NavArrowDown,
  NavArrowRight,
  NavArrowUp,
} from "~/ui/icons";
import { MENU_ITEM, POPUP } from "~/ui/Menu";
import { Kbd, Tooltip } from "~/ui/Tooltip";

/**
 * Which change of the file the cursor is on, and the buttons that step between them (p and n).
 * Past the last change, n goes on to the next file's first: the button says so.
 */
export function ChangeStepper({ file, full }: { file: FileDiffMetadata; full: boolean }) {
  const review = useService(IReviewService);
  const lines = rows(file, full);
  const cursor = useStore((s) => s.cursor);
  const { at, of } = changeAt(lines, cursor);
  if (!of) return null;
  const last = at >= of;
  return (
    <span className="flex shrink-0 items-center gap-0.5 @max-xl/pane:hidden">
      <span className="pr-1 text-caption whitespace-nowrap text-ink-3 tabular-nums">
        Change {/* As wide as the count, so nothing beside it moves while you step. */}
        <span className="inline-block text-right text-ink-2" style={{ minWidth: `${String(of).length}ch` }}>
          {at || "–"}
        </span>{" "}
        of {of}
      </span>
      <IconButton label="Previous change" action="prev-change" size="sm" onClick={() => review.jumpToChange(-1)}>
        <NavArrowUp />
      </IconButton>
      <IconButton
        label={last ? "Next file's first change" : "Next change"}
        action="next-change"
        size="sm"
        onClick={() => review.jumpToChange(1)}
      >
        <NavArrowDown />
      </IconButton>
    </span>
  );
}

type Action = MenuAction;

/**
 * What you do to the open file now and then, behind one button: show it whole, comment on it,
 * find it in the file list, and the file list's own right-click rows. Each keeps its key.
 */
export function FileActions({ file, full, image }: { file: FileDiffMetadata; full: boolean; image: boolean }) {
  const services = useServices();
  const review = useService(IReviewService);
  const drafts = useService(IDraftsService);
  // Opening it and marking it viewed are already a click away: the header has both.
  const more = pathActions(file.name, services);
  const first: (Action & { checked?: boolean })[] = [
    ...(image
      ? []
      : [
          {
            label: "Show the whole file",
            icon: full ? <CompressLines /> : <ExpandLines />,
            action: "full-file",
            checked: full,
            run: () => void review.showWholeFile(file.name, !full),
          },
        ]),
    { label: "Comment on file", icon: <ChatPlusIn />, action: "comment-file", run: () => drafts.startFileComment() },
    { label: "Reveal in the file list", icon: <Crosshair />, action: "reveal", run: () => revealOpenFile(services) },
  ];
  return (
    <Menu.Root>
      <Tooltip label="More for this file">
        <Menu.Trigger
          aria-label="More for this file"
          className="flex size-6 shrink-0 items-center justify-center rounded-control text-ink-2 hover:bg-hover hover:text-ink active:scale-97 data-popup-open:bg-selected data-popup-open:text-ink"
        >
          <More width={16} height={16} weight="bold" />
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal>
        <Menu.Positioner className="z-50 outline-none" sideOffset={4} align="end">
          <Menu.Popup className={`${POPUP} min-w-[230px] p-1`}>
            {first.map((it) => (
              <Menu.Item key={String(it.label)} className={MENU_ITEM} onClick={it.run}>
                <span className="flex size-4 shrink-0 items-center justify-center text-ink-3 [&_svg]:size-3.5">
                  {it.icon}
                </span>
                <span className="min-w-0 flex-1 truncate">{it.label}</span>
                {it.checked ? <Check width={14} height={14} className="text-accent-ink" /> : null}
                <Kbd
                  {...(it.keys !== undefined ? { k: it.keys } : {})}
                  {...(it.action !== undefined ? { action: it.action } : {})}
                  quiet
                />
              </Menu.Item>
            ))}
            {more.length ? <div className="mx-1 my-1 h-px bg-line" /> : null}
            {more.map((it) => (
              <Menu.Item key={String(it.label)} className={MENU_ITEM} onClick={it.run}>
                <span className="flex size-4 shrink-0 items-center justify-center text-ink-3 [&_svg]:size-3.5">
                  {it.icon}
                </span>
                <span className="min-w-0 flex-1 truncate">{it.label}</span>
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** The file and its nearest folders stay readable when header controls crowd the path. */
export function FilePath({
  path,
  fullPath = path,
  previous,
  scope = [],
}: {
  path: string;
  fullPath?: string;
  previous?: string;
  scope?: { line: number; name: string }[];
}) {
  const parts = path.split("/");
  const name = parts.pop() ?? path;
  const parent = `${parts.length > 2 ? "… / " : ""}${parts.slice(-2).join(" / ")}`;

  return (
    <nav aria-label="File path" title={fullPath} className="flex min-w-20 items-center gap-1 overflow-hidden text-body">
      <span className="flex min-w-0 shrink items-center gap-1">
        {parent ? <span className="min-w-0 truncate text-ink-3">{parent} /</span> : null}
        {previous ? <span className="min-w-0 shrink-[999] truncate text-ink-3">{previous} →</span> : null}
        <span className="min-w-0 max-w-full shrink-0 truncate font-medium text-ink">{name}</span>
      </span>
      {scope.map((sym) => (
        <span
          key={`${sym.line}:${sym.name}`}
          className="flex min-w-0 shrink items-center gap-1 text-ink-2 @max-xl/pane:hidden"
        >
          <NavArrowRight width={12} height={12} className="shrink-0 text-ink-3" />
          <span className="truncate font-mono text-caption">{sym.name}</span>
        </span>
      ))}
    </nav>
  );
}
