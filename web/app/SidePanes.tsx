import { lazyRouteComponent } from "@tanstack/react-router";
import { type ReactNode, Suspense, useEffect, useRef } from "react";
import { AgentPane } from "~/modules/ai/ui/AgentPanel";
import { CommentsPane } from "~/modules/comments/ui/ReviewSheet";
import { ChangedFiles } from "~/modules/files/ui/FileList";
import { PeoplePane } from "~/modules/people/ui/People";
import { INavigationService } from "~/modules/review/navigation-service";
import { SearchList } from "~/modules/search/ui/Search";
import { OutlinePanel } from "~/modules/symbols/ui/Outline";
import { scheduleAtNextFrame } from "~/shared/lib/async";
import { DEFAULT_WIDTHS, ILayoutService, MIN_PANEL_WIDTH_PX } from "~/shared/services/layout-service";
import { type Pane, paneOf, showPane } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { readyGitHub, setState, useStore } from "~/shared/state/state";
import { EmptyLine } from "~/ui/EmptyState";
import { useFocusBefore } from "~/ui/focus";
import { ChatLines, CodeBracketsSquare, FolderOpen, GitCompare, Search, Sparks, Users } from "~/ui/icons";
import { Resizer } from "~/ui/Resizer";
import { PaneHeader } from "~/ui/Tabs";

/** What the left pane lists. */
export type FilesView = "changed" | "all" | "search";

export const FILE_VIEWS: { value: FilesView; label: string; icon: React.ReactNode; action?: string }[] = [
  { value: "changed", label: "Changed files", icon: <GitCompare /> },
  { value: "all", label: "All files", icon: <FolderOpen /> },
  { value: "search", label: "Search", icon: <Search />, action: "search" },
];

export const SIDE_VIEWS: { value: Pane; label: string; icon: React.ReactNode }[] = [
  { value: "outline", label: "Outline", icon: <CodeBracketsSquare /> },
  { value: "comments", label: "Comments", icon: <ChatLines /> },
  { value: "ai", label: "AI", icon: <Sparks /> },
  { value: "people", label: "People", icon: <Users /> },
];

const SIDES = {
  left: { panel: "files", edge: "right", line: "shadow-hairline-r", name: "Files" },
  right: { panel: "outline", edge: "left", line: "shadow-hairline-l", name: "Beside the code" },
} as const;

/** A side pane: its width, the line against the code, and the edge that is dragged. */
export function PaneShell({ side, children }: { side: "left" | "right"; children: ReactNode }) {
  const layout = useService(ILayoutService);
  const { panel, edge, line, name } = SIDES[side];
  const width = useStore((s) => s.widths[panel]);
  return (
    <aside
      aria-label={name}
      className={`relative z-10 flex min-h-0 max-w-[36vw] shrink-0 flex-col bg-canvas max-[1099px]:max-w-[calc(100vw-48px)] ${line}`}
      style={{ width }}
    >
      <Resizer
        edge={edge}
        label={`Resize the ${side} pane`}
        value={width}
        min={MIN_PANEL_WIDTH_PX}
        max={layout.getMaxPanelWidth(panel)}
        onChange={(px) => layout.setPanelWidth(panel, px)}
        onReset={() => layout.setPanelWidth(panel, DEFAULT_WIDTHS[panel])}
      />
      {children}
    </aside>
  );
}

// Loaded once you ask for it. Search is there from the start: what you type right after opening it
// has to land in its field, not in the page's shortcuts.
export const AllFiles = lazyRouteComponent(() => import("~/modules/files/ui/AllFiles"), "AllFiles");

/** Where to go: the files that changed, every file, or a search of them. */
export function LeftPane() {
  const navigation = useService(INavigationService);
  const none = useStore((s) => s.files.length === 0);
  const view = useStore(
    (s): FilesView => (s.searchOpen ? "search" : (s.fileScope ?? (s.files.length ? "changed" : "all"))),
  );
  const show = (to: FilesView) => {
    if (to === "search") return navigation.openSearch();
    setState({ fileScope: to, searchOpen: false });
  };
  return (
    <PaneShell side="left">
      <PaneHeader label="Which files" value={view} onChange={show} options={FILE_VIEWS} />
      <Suspense fallback={null}>
        {view === "search" ? (
          <SearchList />
        ) : view === "all" ? (
          <AllFiles />
        ) : none ? (
          <EmptyLine className="px-3 pt-3">Nothing changed yet. New edits and commits show here.</EmptyLine>
        ) : (
          <ChangedFiles />
        )}
      </Suspense>
    </PaneShell>
  );
}

/** What goes with the code: this file's symbols, the review's comments, AI, and who knows the code. */
export function RightPane() {
  const pane = useStore(paneOf);
  const hasFile = useStore((s) => s.page === "files" && (s.files.length > 0 || s.browse !== null));
  const comments = useStore((s) => {
    const threads = readyGitHub(s)?.threads.filter((t) => !t.resolved).length ?? 0;
    return threads + s.drafts.filter((d) => !d.proposal).length;
  });
  const views = SIDE_VIEWS.map((v) => (v.value === "comments" ? { ...v, count: comments } : v));
  return (
    <PaneShell side="right">
      <PaneHeader
        label="What is beside the code"
        value={pane}
        onChange={showPane}
        options={hasFile ? views : views.slice(1)}
      />
      {pane === "comments" ? (
        <CommentsPane />
      ) : pane === "ai" ? (
        <AgentPane />
      ) : pane === "people" ? (
        <PeoplePane />
      ) : (
        <OutlinePanel />
      )}
    </PaneShell>
  );
}

/**
 * A side panel in a narrow window: over the code, against its own edge, with the rest dimmed and
 * inert (ReviewWindow). It opens with no animation, from a key, and takes the focus. A click on the
 * dimmed part or Esc closes it and gives the focus back to what had it; a file or symbol picked
 * in it closes it too, and leaves the focus to the code.
 */
export function Overlay({ side, children }: { side: "left" | "right"; children: ReactNode }) {
  const panel = useRef<HTMLDivElement>(null);
  const before = useFocusBefore();
  const dismissed = useRef(false);
  const dismiss = () => {
    dismissed.current = true;
    setState({ overlay: null, ...(side === "right" ? { beside: null } : {}) });
  };
  useEffect(() => {
    // Unless something in it took the focus already: Search's field.
    const moving = scheduleAtNextFrame(() => {
      if (!panel.current?.contains(document.activeElement)) panel.current?.focus({ preventScroll: true });
    });
    return () => {
      moving.dispose();
      if (dismissed.current && before?.isConnected) before.focus({ preventScroll: true });
    };
  }, [before]);
  return (
    <div className={`fixed inset-0 z-40 flex ${side === "right" ? "justify-end" : ""}`}>
      <button
        type="button"
        tabIndex={-1}
        aria-label="Close the panel"
        onClick={dismiss}
        className="absolute inset-0 bg-(--veil)"
      />
      <div
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-label={SIDES[side].name}
        tabIndex={-1}
        onKeyDown={(e) => {
          // Not from a field, which takes Esc itself (Search, the outline's filter), nor from a menu
          // portaled out of the panel. Stopped here: closeNearest would close the next thing.
          const target = e.target as HTMLElement;
          if (e.key !== "Escape" || e.defaultPrevented || !panel.current?.contains(target)) return;
          if (target.closest("input, textarea, [contenteditable=true]")) return;
          e.stopPropagation();
          dismiss();
        }}
        className="relative flex h-full shadow-modal outline-none"
      >
        {children}
      </div>
    </div>
  );
}
