import type { FileDiffMetadata } from "@pierre/diffs";
import type { ReactNode } from "react";
import { ILicenseService } from "~/modules/ai/license-service";
import { available } from "~/modules/commands/actions";
import { diffLineAt, textOfLines } from "~/modules/review/lines";
import { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf, IReviewService } from "~/modules/review/review-service";
import { ILookupService } from "~/modules/symbols/lookup-service";
import { basename } from "~/shared/lib/words";
import { fileQuery, queryClient } from "~/shared/server/query";
import type { Side } from "~/shared/server/wire";
import { IActionRegistry } from "~/shared/services/action-registry";
import { diffLink, fileLink, hostName } from "~/shared/services/host-links";
import { IClipboardService, INotificationService } from "~/shared/services/notification-service";
import type { ServiceAccessor } from "~/shared/state/service";
import { getState, readyGitHub, setState } from "~/shared/state/state";
import { Copy, Link, More, OpenNewWindow, Page } from "~/ui/icons";
import { type MenuItem, selectionOf } from "~/ui/Menu";

/**
 * Links to lines on the repository's host, by the origin's address: no sign-in is needed.
 * `link` is where a reader should land: the lines in the pull request's diff, when the review
 * has one and its diff holds them, else the file's own page. `file` is that page when it isn't
 * `link` already: the file at the pull request's head commit when it is known, else at the
 * branch's last pushed commit (the new side only: the host has no page for a removed line).
 */
function hostLinks(file: FileDiffMetadata, side: Side, start: number, end: number) {
  const s = getState();
  const host = s.data?.web;
  if (!host) return null;
  const permalink =
    side === "additions" ? fileLink(host, file.name, { start, end }, readyGitHub(s)?.pr.headSha ?? host.commit) : null;
  const from = diffLineAt(file, { side, line: start });
  const to = diffLineAt(file, { side, line: end });
  const inDiff = !!host.pr && !!from && !!to && (host.kind === "github" || host.kind === "gitlab");
  if (!inDiff && !permalink) return null;
  // Hashing the path is quicker than a click: the link is there when the menu is used, so the
  // tab it opens is opened by the click itself.
  const links = { on: hostName(host), link: permalink, file: inDiff ? permalink : null };
  if (inDiff)
    void diffLink(host, file.name, side, from, to).then((link) => {
      if (link) links.link = link;
    });
  return links;
}

/** The diff row a node of the page is in. */
function rowOf(node: Node | null) {
  const el = node instanceof Element ? node : node?.parentElement;
  return el?.closest<HTMLElement>("[data-line]") ?? null;
}

/** The side and line of a diff row or its number; unchanged lines count as the new file's unless drawn in the old column. */
function pointOf(row: HTMLElement): { side: Side; line: number } {
  const type = row.dataset["lineType"];
  const old = type === "change-deletion" || (type !== "change-addition" && row.closest("[data-deletions]"));
  return {
    side: old ? "deletions" : "additions",
    line: Number(row.dataset["line"] ?? row.dataset["columnNumber"]),
  };
}

/**
 * Where a text selection ends, in the diff: its side and line, and the split view's column.
 * Where it starts may be gone from the page (a drag scrolls its first rows away), its end not.
 */
export function selectionEnd(text: Selection | null) {
  const row = rowOf(text?.focusNode ?? null);
  if (!text || text.isCollapsed || !row) return null;
  return { ...pointOf(row), column: row.closest("[data-deletions]") ? ("old" as const) : ("new" as const) };
}

/** The rows a text selection starts and ends in, when it crosses lines outside an editor. */
export function draggedRange(text: Selection | null) {
  if (!text || text.isCollapsed) return null;
  const [from, to] = [rowOf(text.anchorNode), rowOf(text.focusNode)];
  if (!from || !to || from === to || from.closest("[contenteditable=true]")) return null;
  return [pointOf(from), pointOf(to)] as const;
}

/** The name right-clicked, when the word under the pointer is one that can be looked up. */
function nameAt(target: Element) {
  const word = target.closest<HTMLElement>("[data-char]")?.textContent?.trim() ?? "";
  return /^[A-Za-z_$][\w$]*$/.test(word) ? word : null;
}

/**
 * A row for one of the page's actions, only while it can run, with its key (yours, if you bound
 * another). A row can say it shorter, or run it on what was clicked rather than at the cursor.
 */
function actionRow(
  services: ServiceAccessor,
  id: string,
  row: { label?: ReactNode; run?: () => void; keyless?: boolean } = {},
): MenuItem[] {
  const action = services.get(IActionRegistry).actions.find((a) => a.id === id);
  if (!action) throw new Error(`The menu names an action "${id}" that isn't registered.`);
  if (!available(action, services)) return [];
  return [
    {
      label: row.label ?? action.label,
      icon: action.icon,
      ...(row.keyless ? {} : { action: action.id }),
      run: row.run ?? (() => action.run(services)),
    },
  ];
}

const named = (what: string, name: string) => (
  <>
    {what} <code className="font-mono text-caption text-ink">{name}</code>
  </>
);

/** On a name, where it is defined and used come first: it is what you pointed at. */
function symbolRows(services: ServiceAccessor, name: string): MenuItem[] {
  const lookups = services.get(ILookupService);
  const more = [
    ...actionRow(services, "type-definition", { run: () => void lookups.lookUp("type", { name }) }),
    ...actionRow(services, "implementations", { run: () => void lookups.lookUp("implementations", { name }) }),
  ];
  return [
    ...actionRow(services, "definition", {
      label: named("Go to definition of", name),
      run: () => void lookups.lookUp("definition", { name }),
    }),
    ...actionRow(services, "references", { run: () => void lookups.lookUp("references", { name }) }),
    ...actionRow(services, "callers", { run: () => void lookups.lookUp("callers", { name }) }),
    ...(more.length ? [{ label: "More", icon: <More />, items: more }] : []),
    // The name as text: found where no language server knows the file. Its key opens an empty search.
    ...actionRow(services, "search", {
      label: named("Search the repository for", name),
      keyless: true,
      run: () => {
        setState((s) => ({ search: { ...s.search, query: name, regex: false } }));
        services.get(INavigationService).openSearch();
      },
    }),
    null,
  ];
}

/** The selected text's own copy, above the rest. */
const copySelection = (services: ServiceAccessor, picked: string, label: string): MenuItem[] =>
  picked
    ? [
        {
          label,
          icon: <Copy />,
          keys: "Mod+c",
          run: () => services.get(IClipboardService).copy(picked, "the selection"),
        },
        null,
      ]
    : [];

/**
 * Right-click on a line or its number: it becomes the cursor and the menu acts on it, or on the
 * selected lines when it is drawn as one of them; on a name, its lookups come first. Cards, text
 * boxes and the suggestion editor keep the browser's menu.
 */
export function lineMenu(target: Element, services: ServiceAccessor): MenuItem[] | null {
  const row = target.closest<HTMLElement>("[data-line], [data-column-number]");
  const file = currentFileOf(getState());
  if (!row || !file || target.closest("[contenteditable=true]")) return null;
  const here = pointOf(row);
  const review = services.get(IReviewService);
  const text = selectionOf(target);
  const { cursor, quietCursor } = getState();
  if (cursor === quietCursor || !row.hasAttribute("data-selected-line"))
    setState({ cursor: here, anchor: null, focused: null });
  const range = review.getSelection() ?? { side: here.side, start: here.line, end: here.line };
  const { side } = range;
  const name = nameAt(target);
  const where = range.start === range.end ? `${range.start}` : `${range.start}-${range.end}`;
  const path = side === "deletions" ? (file.prevName ?? file.name) : file.name;
  const link = hostLinks(file, side, range.start, range.end);
  const viewed = getState().viewed.has(file.name);
  const full = getState().fullFiles.has(file.name);
  const picked = text?.toString() ?? "";
  const lines = range.start === range.end ? "line" : "lines";
  const copies = [
    {
      what: lines,
      alone: range.start === range.end ? "Line" : "Lines",
      icon: <Copy />,
      run: () => {
        const copy = (text: string) => services.get(IClipboardService).copy(text, `the ${lines}`);
        // The lines are on screen: nothing to ask nit for, and nothing to wait on.
        const shown = textOfLines(file, side, range.start, range.end);
        if (shown !== null) return copy(shown);
        services
          .get(IReviewService)
          .getFileContents(file)
          .then(
            (c) => {
              const text = (side === "deletions" ? c.old : c.new) ?? "";
              copy(
                text
                  .split("\n")
                  .slice(range.start - 1, range.end)
                  .join("\n"),
              );
            },
            couldNotRead(services, lines),
          );
      },
    },
    {
      what: `${basename(path)}:${where}`,
      icon: <Page />,
      run: () => services.get(IClipboardService).copy(`${path}:${where}`, "the location"),
    },
    ...(link
      ? [
          {
            what: `${link.on} link`,
            icon: <Link />,
            run: () => link.link && services.get(IClipboardService).copy(link.link, `the ${link.on} link`),
          },
        ]
      : []),
    // Beside the link into the pull request's diff, the file's own page at that commit.
    ...(link?.file
      ? [
          {
            what: "file permalink",
            alone: "File permalink",
            icon: <Page />,
            run: () => link.file && services.get(IClipboardService).copy(link.file, "the file's permalink"),
          },
        ]
      : []),
  ];
  return [
    // Beside the row that opens the other copies, it says which one it is.
    ...copySelection(services, picked, copies.length > 2 ? "Copy selection" : "Copy"),
    ...(name ? symbolRows(services, name) : []),
    ...actionRow(services, "comment", { label: "Comment" }),
    // Community: it stays in the menu, says it is Pro's, and opens nit Pro in Settings.
    ...actionRow(services, "ask", { label: services.get(ILicenseService).isAiLocked ? "Ask AI · nit Pro" : "Ask AI" }),
    ...actionRow(services, "suggest", { label: "Suggest a change" }),
    ...actionRow(services, "revert-change", { label: "Revert this change" }),
    null,
    ...actionRow(services, "open-in-editor"),
    // More than two things to copy fold into one row, so they don't crowd the rest out.
    ...(copies.length > 2
      ? [
          {
            label: "Copy",
            icon: <Copy />,
            items: copies.map((c) => ({ label: c.alone ?? c.what, icon: c.icon, run: c.run })),
          },
        ]
      : copies.map((c) => ({ label: `Copy ${c.what}`, icon: c.icon, run: c.run }))),
    ...(link
      ? [
          {
            label: `Open on ${link.on}`,
            icon: <OpenNewWindow />,
            run: () => link.link && void window.open(link.link, "_blank", "noopener"),
          },
        ]
      : []),
    null,
    ...actionRow(services, "viewed", { label: viewed ? "Mark as not viewed" : "Mark as viewed" }),
    ...actionRow(services, "full-file", { label: full ? "Fold unchanged lines" : "Show the whole file" }),
  ];
}

/** For a copy whose lines couldn't be read: the menu has closed, so a toast says so. */
const couldNotRead = (services: ServiceAccessor, lines: string) => () =>
  services.get(INotificationService).error(`Couldn't read the ${lines} to copy. Try again in a moment.`);

/**
 * Right-click in a file outside the review: the line becomes the cursor, unless it is one of the
 * lines dragged over (`range`), which the menu then acts on. Nothing here writes to the review.
 */
export function fileMenu(
  target: Element,
  services: ServiceAccessor,
  range: { start: number; end: number } | null,
): MenuItem[] | null {
  const row = target.closest<HTMLElement>("[data-line], [data-column-number]");
  const browse = getState().browse;
  if (!row || !browse || target.closest("[contenteditable=true]")) return null;
  const { line } = pointOf(row);
  const held = range && line >= range.start && line <= range.end ? range : null;
  if (!held) setState({ browse: { ...browse, line } });
  const { start, end } = held ?? { start: line, end: line };
  const { path } = browse;
  const where = start === end ? `${start}` : `${start}-${end}`;
  const lines = start === end ? "line" : "lines";
  const name = nameAt(target);
  const clipboard = services.get(IClipboardService);
  return [
    ...copySelection(services, selectionOf(target)?.toString() ?? "", "Copy selection"),
    ...(name ? symbolRows(services, name) : []),
    ...actionRow(services, "open-in-editor"),
    {
      label: `Copy ${lines}`,
      icon: <Copy />,
      run: () =>
        void queryClient.query(fileQuery(getState().rev, path)).then(
          (c) =>
            clipboard.copy(
              (c.new ?? "")
                .split("\n")
                .slice(start - 1, end)
                .join("\n"),
              `the ${lines}`,
            ),
          couldNotRead(services, lines),
        ),
    },
    {
      label: `Copy ${basename(path)}:${where}`,
      icon: <Page />,
      run: () => clipboard.copy(`${path}:${where}`, "the location"),
    },
    null,
    ...actionRow(services, "back"),
  ];
}
