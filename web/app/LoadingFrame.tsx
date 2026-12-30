import { Overview } from "~/modules/pull-request/ui/PullRequest";
import { noop } from "~/shared/lib/lifecycle";
import { paneOf } from "~/shared/sheets";
import { useLastSeen } from "~/shared/state/last-seen";
import { type Page, readyGitHub, useStore } from "~/shared/state/state";
import { Skeleton, Spinner, statusItem } from "~/ui/marks";
import { PaneHeader } from "~/ui/Tabs";
import { FILE_VIEWS, PaneShell, SIDE_VIEWS } from "./SidePanes";
import { TitleBar } from "./TitleBar";

/**
 * The review's window before the review is in: the same bars and panes in the same places, so what
 * loads fills them and moves nothing. The grey bars stand on the rows that are coming, at their
 * height, and show only if the wait is long enough to see; the step under way is in the status bar.
 */
export function LoadingFrame() {
  const focus = useStore((s) => s.focusMode);
  return focus ? <FocusPlace /> : <WindowPlace />;
}

/** Focus mode's: the rail of files, the code's column, and the bar under it. */
function FocusPlace() {
  return (
    <div className="flex h-full" aria-busy="true">
      <div className="w-10 shrink-0 bg-canvas shadow-hairline-r" />
      <div className="flex min-w-0 flex-1 flex-col bg-page">
        <div className="flex h-9 shrink-0 items-center px-[max(0.75rem,calc((100%-60rem)/2))] shadow-hairline-b">
          <Skeleton className="coming w-48" />
        </div>
        <div className="mx-auto flex min-h-0 w-full max-w-[60rem] flex-1 flex-col shadow-hairline-x">
          <Middle page="files" />
        </div>
        <div className="flex h-8 shrink-0 items-center px-4 text-caption text-ink-3 shadow-hairline-t">
          <StepNow />
        </div>
      </div>
    </div>
  );
}

function WindowPlace() {
  const narrow = useStore((s) => s.narrow);
  const left = useStore((s) => s.sidebar);
  const page = useStore((s) => s.page);
  const isRemembered = useStore((s) => s.page === "overview" && readyGitHub(s) !== null);
  const rail = useStore((s) => s.widths.outline);
  const right = useStore((s) => s.beside !== null || (s.outlineOpen && s.page === "files"));
  return (
    <div className="flex h-full flex-col" aria-busy="true">
      <TitleBar />
      <div className="flex min-h-0 flex-1">
        {left && !narrow ? <LeftPlace /> : null}
        {isRemembered ? (
          <Overview />
        ) : (
          <div className="flex min-w-0 flex-1 flex-col bg-page">
            <div className="flex h-9 shrink-0 items-center pl-3 shadow-hairline-b">
              <Skeleton className="coming w-48" />
            </div>
            <Middle page={page} />
          </div>
        )}
        {page === "overview" && !isRemembered && !right && !narrow ? (
          <div className="max-w-[36vw] shrink-0 bg-canvas shadow-hairline-l" style={{ width: rail }}>
            <div className="h-9 shadow-hairline-b" />
          </div>
        ) : null}
        {right && !narrow ? <RightPlace /> : null}
      </div>
      <footer className="relative z-20 flex h-6 shrink-0 items-center bg-canvas px-1 whitespace-nowrap shadow-hairline-t">
        <StepNow />
      </footer>
    </div>
  );
}

function LeftPlace() {
  const isSearching = useStore((s) => s.searchOpen);
  const lastSeen = useLastSeen();
  return (
    <PaneShell side="left">
      <PaneHeader label="Which files" value={isSearching ? "search" : "changed"} options={FILE_VIEWS} onChange={noop} />
      <FieldPlace />
      <Rows of={TREE} count={lastSeen ? Math.min(lastSeen.files * 1.4, 40) : 14} />
    </PaneShell>
  );
}

function RightPlace() {
  const page = useStore((s) => s.page);
  const pane = useStore(paneOf);
  return (
    <PaneShell side="right">
      <PaneHeader
        label="What is beside the code"
        value={pane}
        options={page === "files" ? SIDE_VIEWS : SIDE_VIEWS.slice(1)}
        onChange={noop}
      />
      {pane === "outline" ? <FieldPlace /> : <div className="h-2" />}
      <Rows of={SYMBOLS} count={9} />
    </PaneShell>
  );
}

/** The step under way. */
function StepNow() {
  const step = useStore((s) => s.loading.findLast((l) => !l.done));
  return step ? (
    <output className={`coming ${statusItem("text-ink-3 hover:bg-transparent")}`}>
      <Spinner />
      {step.label}
    </output>
  ) : null;
}

/** Where the filter box comes: the box itself, so only its text arrives. */
const FieldPlace = () => (
  <div className="shrink-0 px-2 pt-2 pb-1.5">
    <div className="h-7 rounded-control bg-field" />
  </div>
);

/** How far in a row starts and how long its name is, in pixels: a tree's shape, and an outline's. */
const TREE: [indent: number, width: number][] = [
  [0, 44],
  [22, 96],
  [44, 72],
  [44, 88],
  [22, 64],
  [44, 104],
  [44, 60],
  [44, 92],
  [44, 76],
];
const SYMBOLS: [indent: number, width: number][] = [
  [0, 104],
  [0, 72],
  [0, 88],
  [0, 128],
  [0, 56],
];

function Rows({ of, count }: { of: [indent: number, width: number][]; count: number }) {
  return (
    <div aria-hidden className="coming min-h-0 flex-1 overflow-hidden px-3">
      {Array.from({ length: Math.ceil(count) }, (_, i) => {
        const row = of[i % of.length];
        if (!row) return null;
        const [indent, width] = row;
        return (
          // biome-ignore lint/suspicious/noArrayIndexKey: bars that never move
          <div key={i} className="flex h-7 items-center gap-2" style={{ paddingLeft: indent }}>
            <Skeleton className="size-3.5 rounded-chip" />
            <span style={{ width }}>
              <Skeleton />
            </span>
          </div>
        );
      })}
    </div>
  );
}

/** Lines of code, 20px each as the diff draws them, or the head and text of a page. */
const CODE = [
  38, 52, 46, 0, 24, 58, 64, 41, 30, 0, 22, 47, 69, 54, 36, 18, 0, 33, 61, 49, 27, 55, 44, 0, 20, 63, 51, 35,
];
function Middle({ page }: { page: Page }) {
  if (page !== "files")
    return (
      <div aria-hidden className="coming space-y-3 px-3 pt-6">
        <Skeleton className="h-3 w-80" />
        <Skeleton className="w-56" />
        <Skeleton className="mt-8 w-[60%]" />
        <Skeleton className="w-[48%]" />
      </div>
    );
  return (
    <div aria-hidden className="coming min-h-0 flex-1 overflow-hidden pt-2.5 pl-14">
      {CODE.map((width, i) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: bars that never move
        <div key={i} className="flex h-5 items-center">
          <span style={{ width: `${width}%` }}>{width ? <Skeleton /> : null}</span>
        </div>
      ))}
    </div>
  );
}
