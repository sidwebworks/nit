import { Menu } from "@base-ui/react/menu";
import { type ReactNode, useMemo, useState } from "react";
import { IJobService } from "~/modules/ai/job-service";
import { useIsAiLocked } from "~/modules/ai/license-service";
import { useProGate } from "~/modules/ai/ui/CoReviewButton";
import { listedOf } from "~/modules/review/viewed-service";
import { ASIDE } from "~/modules/settings/settings-defs";
import type { Prefs } from "~/shared/server/wire";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { isAiBusy, readyGitHub, type State, useStore, useStoreList } from "~/shared/state/state";
import { IconButton } from "~/ui/Button";
import { EmptyLine } from "~/ui/EmptyState";
import {
  ArrowsInLineVertical,
  ArrowsOutLineVertical,
  Check,
  EyeClosed,
  NumberedListLeft,
  Refresh,
  Sparks,
} from "~/ui/icons";
import { MENU_ITEM, POPUP } from "~/ui/Menu";
import { TextSegmented } from "~/ui/Segmented";
import { Tooltip } from "~/ui/Tooltip";
import { usePending } from "~/ui/use-work";
import { type FileFilter, filesBy } from "../change-parts";
import { tree } from "../reveal";
import { ChangedTree } from "./ChangedTree";
import { GuideList } from "./Guide";

/** The kinds Settings sets aside, with whitespace changes beside them, viewed files last. */
const HIDE: { pref: keyof Prefs; label: string; category?: string }[] = [
  ...ASIDE.filter((a) => a.key !== "hideViewed").map((a) => ({ pref: a.key, label: a.label, category: a.category })),
  { pref: "hideWhitespace", label: "Whitespace changes", category: "formatting" },
  ...ASIDE.filter((a) => a.key === "hideViewed").map((a) => ({ pref: a.key, label: a.label })),
];

/** Closes every folder of the tree, then opens them all again. */
export function FoldButton({ startsClosed = false }: { startsClosed?: boolean }) {
  const [closed, setClosed] = useState(startsClosed);
  return (
    <IconButton
      size="sm"
      label={closed ? "Expand all folders" : "Collapse all folders"}
      onClick={() => {
        tree.fold?.(closed);
        setClosed(!closed);
      }}
    >
      {closed ? <ArrowsOutLineVertical /> : <ArrowsInLineVertical />}
    </IconButton>
  );
}

/** What the button does as things are, or what it waits for. */
function guideLabel({
  ordering,
  has,
  on,
  busy,
  locked,
}: Record<"ordering" | "has" | "on" | "busy" | "locked", boolean>) {
  if (ordering) return "AI is ordering the files";
  if (has) return on ? "Show the files as a tree" : "Show the suggested reading order";
  if (busy) return "AI is working on this review. Ask for a reading order when it's done.";
  return locked ? "Ask AI for a reading order · nit Pro" : "Ask AI for a reading order";
}

/** Claude's reading order: asks for one, then switches between it and the tree. */
function GuideButton() {
  const jobs = useService(IJobService);
  const preferences = useService(IPreferencesService);
  const has = useStore((s) => !!s.data?.guide);
  const on = useStore((s) => s.prefs.guided && !!s.data?.guide);
  const busy = useStore(isAiBusy);
  const ordering = useStore((s) => s.job?.state === "running" && s.job.kind === "guide");
  // Community: the button stays, says it is Pro's, and opens nit Pro in Settings.
  const locked = useIsAiLocked();
  const gate = useProGate();
  // The request shows here while it is on its way; the job it starts shows in the list's foot.
  const [asking, ask] = usePending(() => gate(() => jobs.guide()));
  const label = guideLabel({ ordering, has, on, busy, locked });
  const again = busy
    ? "AI is working on this review. Make the order again when it's done."
    : "Make the reading order again";
  const off = !has && busy;
  return (
    <>
      {/* An order kept from before puts files changed in since at its end: this asks for a new one. */}
      {on && !ordering ? (
        <IconButton size="sm" label={again} disabled={busy} explained loading={asking} onClick={ask}>
          <Refresh />
        </IconButton>
      ) : null}
      <IconButton
        size="sm"
        label={label}
        disabled={off}
        explained
        loading={ordering || asking}
        aria-pressed={has ? on : undefined}
        className="aria-pressed:text-accent-ink"
        onClick={has ? () => preferences.updatePreferences({ guided: !on }) : ask}
      >
        {/* An order to switch to; before there is one, the button asks the AI for it. */}
        {has ? <NumberedListLeft /> : <Sparks />}
      </IconButton>
    </>
  );
}

/**
 * Sets aside what isn't the change itself: lockfiles, generated code, snapshots (as
 * .gitattributes or convention says), tests, docs, and the files you've already viewed.
 */
function HideMenu({ hidden }: { hidden: number }) {
  const preferences = useService(IPreferencesService);
  const prefs = useStore((s) => s.prefs);
  const categories = useStore((s) => s.categories);
  // The same files the progress counts: viewed marks on paths no longer in the change aren't.
  const viewed = useStore((s) => listedOf(s).viewed);
  const counts = useMemo(() => {
    const by = new Map<string, number>();
    for (const category of Object.values(categories)) by.set(category, (by.get(category) ?? 0) + 1);
    return by;
  }, [categories]);
  const count = (c?: string) => (c ? (counts.get(c) ?? 0) : viewed);
  return (
    <Menu.Root>
      <Tooltip label={hidden ? `Hide files: ${hidden} hidden` : "Hide files"}>
        <Menu.Trigger
          className="relative flex size-6 shrink-0 items-center justify-center rounded-control text-ink-2 hover:bg-hover hover:text-ink active:scale-97 data-popup-open:bg-selected"
          aria-label={hidden ? `Hide files, ${hidden} hidden` : "Hide files"}
        >
          <EyeClosed width={14} height={14} />
          {hidden ? <span className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-accent-solid" /> : null}
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal>
        <Menu.Positioner className="z-50 outline-none" sideOffset={4} align="end">
          <Menu.Popup className={`${POPUP} min-w-[210px] p-1`}>
            <div className="px-2 pt-1 pb-1.5 text-caption text-ink-3">Hide</div>
            {HIDE.map((h) => (
              <Menu.CheckboxItem
                key={h.pref}
                checked={!!prefs[h.pref]}
                onCheckedChange={(on) => preferences.updatePreferences({ [h.pref]: on })}
                closeOnClick={false}
                className={MENU_ITEM}
              >
                <span className="flex size-4 shrink-0 items-center justify-center text-accent-ink">
                  <Menu.CheckboxItemIndicator>
                    <Check width={14} height={14} />
                  </Menu.CheckboxItemIndicator>
                </span>
                <span className="flex-1">{h.label}</span>
                <span className="text-caption text-ink-3 tabular-nums">{count(h.category)}</span>
              </Menu.CheckboxItem>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** The buttons at the end of a tree's filter, over the room the filter leaves them. */
export const TreeTools = ({ children }: { children: ReactNode }) => (
  <div className="absolute top-2 right-2 z-10 flex h-7 items-center">{children}</div>
);

type FilesInputs = {
  shown: string[];
  viewed: ReadonlySet<string>;
  drafts: State["drafts"];
  threads: readonly { path: string; resolved: boolean }[];
  findings: readonly { path: string }[];
};

const NO_THREADS: FilesInputs["threads"] = [];
const NO_FINDINGS: FilesInputs["findings"] = [];

/** The files each filter keeps, for a list and its marks: a new state object with the same inputs keeps the answer. */
const filesFor = new WeakMap<FilesInputs["shown"], { inputs: FilesInputs; out: ReturnType<typeof filesBy> }>();

function sameInputs(a: FilesInputs, b: FilesInputs) {
  return a.viewed === b.viewed && a.drafts === b.drafts && a.threads === b.threads && a.findings === b.findings;
}

/** The files each filter keeps, worked out only when what decides it changes: cursor moves and the like don't touch it. */
export function filesOf(s: State) {
  const shown = listedOf(s).shown;
  const inputs: FilesInputs = {
    shown,
    viewed: s.viewed,
    drafts: s.drafts,
    threads: readyGitHub(s)?.threads ?? NO_THREADS,
    findings: s.security?.findings ?? NO_FINDINGS,
  };
  const kept = filesFor.get(shown);
  if (kept && sameInputs(kept.inputs, inputs)) return kept.out;
  const out = filesBy(inputs);
  filesFor.set(shown, { inputs, out });
  return out;
}

/** The list's filters, and what one says when it keeps no file. */
const FILTERS: { value: FileFilter; label: string; none: string }[] = [
  { value: "unviewed", label: "Unviewed", none: "No unviewed files left." },
  { value: "findings", label: "Findings", none: "No file has a finding to answer." },
  { value: "comments", label: "Comments", none: "No file has a comment." },
];

/** The chips over the list, each with how many files it keeps. Pressed again, the list has them all. */
function FileFilters({ filter, onChange }: { filter: FileFilter; onChange: (filter: FileFilter) => void }) {
  const counts = useStoreList((s) => FILTERS.map((f) => filesOf(s)[f.value].length));
  return (
    <TextSegmented
      label="Show only"
      value={filter}
      onChange={onChange}
      none="all"
      className="shrink-0 flex-wrap px-2 pt-1"
      options={FILTERS.map((f, i) => ({
        value: f.value,
        label: (
          <>
            {f.label} <span className="text-ink-3 tabular-nums">{counts[i]}</span>
          </>
        ),
      }))}
    />
  );
}

/** The files of the change: as a tree, or in the order AI suggests reading them, all or those a chip keeps. */
export function ChangedFiles() {
  const guided = useStore((s) => s.prefs.guided && !!s.data?.guide);
  const hidden = useStore((s) => listedOf(s).hidden);
  const [filter, setFilter] = useState<FileFilter>("all");
  const paths = useStoreList((s) => filesOf(s)[filter]);
  const tools = (
    <>
      <HideMenu hidden={hidden} />
      <GuideButton />
    </>
  );
  const chips = <FileFilters filter={filter} onChange={setFilter} />;
  // A chip that keeps no file says so, and the way back to them all.
  const none =
    paths.length || filter === "all" ? null : (
      <EmptyLine className="px-3 pt-3">
        {FILTERS.find((f) => f.value === filter)?.none}{" "}
        <button type="button" onClick={() => setFilter("all")} className="text-accent-ink hover:underline">
          Show all files
        </button>
      </EmptyLine>
    );
  if (guided)
    return (
      <>
        <div className="flex h-9 shrink-0 items-center pr-2 pl-3 text-caption text-ink-3">
          Suggested reading order
          <span className="ml-auto flex items-center">{tools}</span>
        </div>
        {chips}
        {none ?? <GuideList paths={paths} />}
      </>
    );
  return (
    <>
      {chips}
      {none ?? (
        <div className="relative flex min-h-0 flex-1 flex-col">
          <ChangedTree paths={paths} />
          <TreeTools>
            <FoldButton />
            {tools}
          </TreeTools>
        </div>
      )}
    </>
  );
}
