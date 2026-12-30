import { preparePresortedFileTreeInput } from "@pierre/trees";
import { FileTree, useFileTree } from "@pierre/trees/react";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo } from "react";
import { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf } from "~/modules/review/review-service";
import { allFilesQuery } from "~/shared/server/query";
import { IClipboardService } from "~/shared/services/notification-service";
import type { ServiceAccessor } from "~/shared/state/service";
import { useService, useServices } from "~/shared/state/service";
import { getState, useStore } from "~/shared/state/state";
import { EmptyLine } from "~/ui/EmptyState";
import { Copy, Page } from "~/ui/icons";
import { type MenuItem, RightClick } from "~/ui/Menu";
import { tree } from "../reveal";
import { STATUS_NAMES, withTools } from "../tree-look";
import { statusOf } from "./ChangedTree";
import { FoldButton, TreeTools } from "./FileList";
import { fileMenu, inFileManager } from "./file-menu";
import { folderItem, letGoOfTree, pickOnly, TREE_OPTIONS, useTreeHandle } from "./tree-parts";

/** Right-click on a row: a changed file's own actions, or what any file and folder can do. */
function rowMenu(target: Element, services: ServiceAccessor): MenuItem[] | null {
  const row = target.closest<HTMLElement>("[data-item-path]");
  const path = row?.dataset["itemPath"]?.replace(/\/$/, "");
  if (!row || !path) return null;
  const isFile = row.dataset["itemType"] === "file";
  const changed = isFile ? fileMenu(path, services) : null;
  if (changed) return changed;
  const open = () => services.get(INavigationService).openLocation({ path, line: 1 });
  return [
    ...(isFile ? [{ label: "Open", icon: <Page />, run: open }] : []),
    { label: "Copy path", icon: <Copy />, run: () => services.get(IClipboardService).copy(path, "the path") },
    inFileManager(path, services),
  ];
}

/** Folders before files, each by name, as an editor lists them. */
function byFolder(a: string, b: string): number {
  let at = 0;
  for (;;) {
    const x = a.indexOf("/", at);
    const y = b.indexOf("/", at);
    if ((x === -1) !== (y === -1)) return x === -1 ? 1 : -1;
    const one = a.slice(at, x === -1 ? undefined : x);
    const other = b.slice(at, y === -1 ? undefined : y);
    if (one !== other) return NAMES.compare(one, other) || (one < other ? -1 : 1);
    if (x === -1) return 0;
    at = x + 1;
  }
}
const NAMES = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

/** Every file of the repository, the changed ones marked: any of them opens beside the review. */
export function AllFiles() {
  const rev = useStore((s) => s.rev);
  const { data, error } = useQuery(allFilesQuery(rev));
  if (!data)
    return (
      <EmptyLine className="px-3 pt-3">
        <span className="coming">{error ? "nit couldn't list the files." : "Reading files…"}</span>
      </EmptyLine>
    );
  // A tree is made for its paths: another list of them is another tree.
  return <Files key={rev} paths={data.toSorted(byFolder)} />;
}

function Files({ paths }: { paths: string[] }) {
  const navigation = useService(INavigationService);
  const services = useServices();
  const current = useStore((s) => s.browse?.path ?? currentFileOf(s)?.name);
  // The tree reads its input once, when it is made: keep the same paths from re-preparing it.
  const preparedInput = useMemo(() => preparePresortedFileTreeInput(paths), [paths]);
  const { model } = useFileTree({
    ...TREE_OPTIONS,
    preparedInput,
    labels: { searchPlaceholder: "Go to file", gitStatusTitles: STATUS_NAMES, containsGitStatusTitle: "Has changes" },
    initialExpansion: "closed",
    gitStatus: statusOf(getState().files),
    onSelectionChange: (selected) => {
      const path = selected.at(-1);
      const s = getState();
      const here = s.browse?.path ?? currentFileOf(s)?.name;
      if (path && folderItem(model, path)) return pickOnly(model, here);
      if (!path || path === here || !model.getItem(path)) return;
      navigation.openLocation({ path, line: 1 });
      letGoOfTree(model);
    },
  });
  useTreeHandle(model, paths);
  // The file you are reading is the row picked, its folders open.
  useEffect(() => {
    if (current && !model.getSearchValue()) tree.reveal?.(current);
  }, [current, model]);
  return (
    <RightClick resolve={(target) => rowMenu(target, services)} className="relative flex min-h-0 flex-1 flex-col">
      <FileTree model={model} className="min-h-0 flex-1" style={withTools(1)} />
      <TreeTools>
        <FoldButton startsClosed />
      </TreeTools>
    </RightClick>
  );
}
