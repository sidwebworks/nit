import { Toggle } from "@base-ui/react/toggle";
import { type FileDiffMetadata, parseDiffFromFile } from "@pierre/diffs";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { FindingsBar } from "~/modules/ai/ui/FindingsBar";
import { HeaderOwners } from "~/modules/people/ui/People";
import { stats, withoutMarks, withTokenDiff } from "~/modules/review/lines";
import { enclosingSymbolsOf } from "~/modules/review/navigation-service";
import { currentFileOf, IReviewService } from "~/modules/review/review-service";
import { FocusBar } from "~/modules/review/ui/Focus";
import { IViewedService } from "~/modules/review/viewed-service";
import { useOutline } from "~/modules/symbols/outline-model";
import { basename } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import { lockfileQuery, tokenDiffQuery } from "~/shared/server/query";
import { ILayoutService } from "~/shared/services/layout-service";
import { INotificationService } from "~/shared/services/notification-service";
import { IPreferencesService } from "~/shared/services/preferences-service";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { LineCounts } from "~/ui/files";
import { AlignJustify, Blame, Check, PixelDiff, ViewColumns2 } from "~/ui/icons";
import { Chip } from "~/ui/marks";
import { Segmented, TextSegmented } from "~/ui/Segmented";
import { Tooltip } from "~/ui/Tooltip";
import { hashText } from "../code-view";
import { hasPixelDiff, isImage, renameOf } from "../file-facts";
import { DiffCode, useCodeScroller, useCopyPastScreen, useDragSelection, useQuietingClicks } from "./DiffCode";
import { ChangeStepper, FileActions, FilePath } from "./FileHeaderParts";
import { ImageDiff } from "./ImageDiff";
import { isLockfile, LockfileChanges } from "./LockfileChanges";
import { NoLines } from "./NoLines";
import { SelectionBar } from "./SelectionBar";

/** A label with a shorter form for a narrow pane. */
function Wide({ short, children }: { short: string; children: string }) {
  return (
    <>
      <span className="@max-2xl/pane:hidden">{children}</span>
      <span className="@2xl/pane:hidden">{short}</span>
    </>
  );
}

const STYLE_OPTIONS = [
  { value: "split" as const, label: "Split", icon: <ViewColumns2 width={14} height={14} />, action: "style" },
  { value: "unified" as const, label: "Unified", icon: <AlignJustify width={14} height={14} />, action: "style" },
];
/** A changed picture's own layouts: side by side, stacked, or its pixel diff. */
const IMAGE_OPTIONS = [
  { value: "split" as const, label: "Side by side", icon: <ViewColumns2 width={14} height={14} />, action: "style" },
  { value: "unified" as const, label: "Stacked", icon: <AlignJustify width={14} height={14} />, action: "style" },
  { value: "diff" as const, label: "Pixel diff", icon: <PixelDiff width={14} height={14} />, action: "imageDiff" },
];

/**
 * The file's diff since you marked it viewed: your viewed copy against the file now. Null until
 * loaded, or when nit didn't keep the viewed copy (a file marked before it did).
 */
function useSinceViewed(file: FileDiffMetadata | null, on: boolean) {
  const review = useService(IReviewService);
  const notifications = useService(INotificationService);
  // Kept with its file, so the last one's is never drawn for this one.
  const [since, setSince] = useState<{ file: FileDiffMetadata; diff: FileDiffMetadata } | null>(null);
  useEffect(() => {
    if (!file || !on) return;
    let alive = true;
    void Promise.all([api.viewedText(file.name), review.getFileContents(file)]).then(
      ([then, now]) => {
        if (!alive) return;
        if (then.text === null || now.new === null) {
          setState({ sinceViewed: null });
          return notifications.error("nit didn't keep this file as you viewed it, so it can't show just what changed.");
        }
        setSince({
          file,
          diff: parseDiffFromFile(
            { name: file.name, contents: then.text, cacheKey: `viewed:${file.name}:${hashText(then.text)}` },
            { name: file.name, contents: now.new },
          ),
        });
      },
      (e) => {
        if (!alive) return;
        setState({ sinceViewed: null });
        notifications.error("Couldn't show what changed since you viewed it", { why: reasonOf(e) });
      },
    );
    return () => {
      alive = false;
    };
  }, [file, on, notifications, review]);
  return on && since?.file === file ? since.diff : null;
}

/**
 * The change as it is drawn: only what changed since you viewed the file while that is asked for,
 * else the file's own, with what changed inside each line marked by syntax token where nit reads the
 * language. Elsewhere Pierre's word diff shows.
 */
function useShownDiff(file: FileDiffMetadata | null) {
  const sinceOn = useStore((s) => !!file && s.sinceViewed === file.name);
  const since = useSinceViewed(file, sinceOn);
  const bySyntax = useStore((s) => s.prefs.inlineChanges === "syntax");
  const rev = useStore((s) => s.rev);
  const { data: tokens, isLoading } = useQuery({
    ...tokenDiffQuery(rev, file?.name ?? ""),
    enabled: !!file && bySyntax && !sinceOn,
  });
  if (!file || since) return { diff: since, isSince: !!since };
  // No marks inside a line until the answer is in, so the word diff never flashes before the token one.
  const diff = tokens ? withTokenDiff(file, tokens) : isLoading ? withoutMarks(file) : file;
  return { diff, isSince: false };
}

/**
 * A lockfile's packages, shown in place of its lines until you ask for those: `shown` while they're
 * read, so its thousands of lines never flash first. A file nit can't read shows its lines.
 */
function usePackages(file: FileDiffMetadata | null, isSince: boolean) {
  const rev = useStore((s) => s.rev);
  const [linesOf, setLinesOf] = useState<string | null>(null);
  const isAsked = !!file && !isSince && isLockfile(file.name) && linesOf !== file.name;
  const { data, isPending } = useQuery({
    ...lockfileQuery(rev, file?.name ?? "", file?.prevName),
    enabled: isAsked,
  });
  return {
    shown: isAsked && (isPending || !!data),
    changes: isAsked ? data : null,
    showLines: () => setLinesOf(file?.name ?? null),
  };
}

/** What the pane has to show for a file: a picture, lines, lines still on their way, or none on either side. */
function contentOf(file: FileDiffMetadata, isSince: boolean, full: boolean): "image" | "lines" | "coming" | "lineless" {
  if (isImage(file.name)) return "image";
  if (isSince || file.hunks.length) return "lines";
  // A big review's file whose lines are still on their way: only its header and counts are here.
  const { add, del } = stats(file);
  if (add + del > 0) return "coming";
  // A binary, an empty file, a rename or a permission: there are no lines to draw, on either side.
  return full && file.type === "rename-pure" ? "lines" : "lineless";
}

/** A file's change: its header, and its lines, its picture, or why it has neither. */
export function DiffPane() {
  const file = useStore((s) => currentFileOf(s));
  const { diff, isSince } = useShownDiff(file ?? null);
  // Pierre throws on expandUnchanged for a partial diff, so only once the file's full text is in.
  const full = useStore((s) => (file ? s.fullFiles.has(file.name) && !file.isPartial : false));
  const style = useStore((s) => s.style);
  const imageDiff = useStore((s) => s.imageDiff);
  const focus = useStore((s) => s.focusMode);
  const pane = useCodeScroller();
  useDragSelection();
  useCopyPastScreen();
  useQuietingClicks();
  const packages = usePackages(file ?? null, isSince);

  if (!file || !diff) return null;
  const content = packages.shown ? "packages" : contentOf(file, isSince, full);
  return (
    <main className="@container/pane flex min-w-0 flex-1 flex-col bg-page">
      <DiffHeader
        file={file}
        counted={isSince ? diff : file}
        full={full}
        hasLines={content !== "image" && content !== "lineless" && content !== "packages"}
      />
      <FindingsBar />
      {/* Focus mode keeps the code to a column a line can be read across. Its own layer: the minimap in it
          stays under the lines of the header and of the pane beside. */}
      <div
        className={`relative isolate min-h-0 flex-1 ${focus ? "mx-auto w-full max-w-[60rem] shadow-hairline-x" : ""}`}
      >
        {content === "packages" ? (
          packages.changes ? (
            <LockfileChanges key={file.name} file={file} changes={packages.changes} onShowLines={packages.showLines} />
          ) : (
            <div className="h-full bg-page" />
          )
        ) : content === "image" ? (
          <div className="h-full overflow-auto overscroll-none" data-diff-scroll="">
            <ImageDiff file={file} layout={style} diff={imageDiff} />
          </div>
        ) : content === "lineless" ? (
          <NoLines key={file.name} file={file} />
        ) : (
          <DiffCode file={file} diff={diff} isSince={isSince} isComing={content === "coming"} full={full} pane={pane} />
        )}
        <SelectionBar />
      </div>
      {focus ? <FocusBar /> : null}
    </main>
  );
}

/** Which file it is and where in it the cursor is, then what can be done with it. `counted`: the diff its counts are of. */
function DiffHeader({
  file,
  counted,
  full,
  hasLines,
}: {
  file: FileDiffMetadata;
  counted: FileDiffMetadata;
  full: boolean;
  hasLines: boolean;
}) {
  const focus = useStore((s) => s.focusMode);
  const isLineless = !hasLines && !isImage(file.name);
  return (
    <header
      className={`relative z-20 flex h-9 shrink-0 items-center gap-2 shadow-hairline-b ${
        // In focus mode its ends line up with the code's column.
        focus ? "px-[max(0.75rem,calc((100%-60rem)/2))]" : "pr-1.5 pl-3"
      }`}
    >
      <FileName file={file} isLineless={isLineless} />
      <HeaderOwners path={file.name} />

      <div className="ml-auto flex shrink-0 items-center gap-1.5">
        {/* Not after the path: the name of what the cursor is in ends it, and changes as you move. */}
        {hasLines ? <LineCounts {...stats(counted)} className="pr-1.5 text-caption @max-lg/pane:hidden" /> : null}
        <ChangeStepper file={file} full={full} />
        <WhichChanges file={file} />
        {isLineless ? null : <BlameToggle />}
        {focus || isLineless ? null : <LayoutChoice file={file} />}
        <FileActions file={file} full={full} image={isImage(file.name)} />
        <ViewedToggle file={file} />
      </div>
    </header>
  );
}

/** Its path, what the cursor is in, and that it was renamed. A change with no lines says the old name itself. */
function FileName({ file, isLineless }: { file: FileDiffMetadata; isLineless: boolean }) {
  const cursor = useStore((s) => s.cursor);
  const outline = useOutline(file.name, file.prevName);
  // Which function or class the cursor is in, from the side it's on.
  const symbols = cursor?.side === "deletions" ? outline?.old : outline?.new;
  const scope = cursor ? enclosingSymbolsOf(symbols, cursor.line).slice(-2) : [];
  // A rename says so: "Moved" when only the folder changed.
  const { from = null, isMoved = false } = renameOf(file) ?? {};
  return (
    <>
      <FilePath
        path={file.name}
        {...(from && !isMoved && !isLineless ? { previous: basename(from) } : {})}
        scope={scope}
      />
      {from ? (
        <Chip tone="accent" title={`Was ${from}`} className="@max-lg/pane:hidden">
          {isMoved ? "Moved" : "Renamed"}
        </Chip>
      ) : null}
    </>
  );
}

/** For a file that changed after you viewed it: all its changes, or only the ones since. */
function WhichChanges({ file }: { file: FileDiffMetadata }) {
  const changedSince = useStore((s) => s.changedSinceViewed.has(file.name));
  const sinceOn = useStore((s) => s.sinceViewed === file.name);
  if (!changedSince) return null;
  return (
    <span className="flex @max-md/pane:hidden">
      <TextSegmented
        label="Which changes"
        value={sinceOn ? "since" : "all"}
        onChange={(v) => setState({ sinceViewed: v === "since" ? file.name : null })}
        options={[
          { value: "all", label: <Wide short="All">All changes</Wide> },
          { value: "since", label: <Wide short="Since viewed">Since you viewed</Wide> },
        ]}
      />
    </span>
  );
}

function LayoutChoice({ file }: { file: FileDiffMetadata }) {
  const layout = useService(ILayoutService);
  const style = useStore((s) => s.style);
  const imageDiff = useStore((s) => s.imageDiff);
  if (hasPixelDiff(file))
    return (
      <span className="flex">
        <Segmented
          size="sm"
          label="Picture layout"
          value={imageDiff ? "diff" : style}
          options={IMAGE_OPTIONS}
          onChange={(v) => (v === "diff" ? layout.showImageDiff(true) : layout.setDiffStyle(v))}
        />
      </span>
    );
  // A picture with one side has nothing to lay out.
  if (isImage(file.name)) return null;
  // Too narrow for two columns, the diff is unified whatever the choice, so the choice hides.
  return (
    <span className="flex @max-[43.75rem]/pane:hidden">
      <Segmented
        size="sm"
        label="Diff layout"
        value={style}
        options={STYLE_OPTIONS}
        onChange={(v) => v !== style && layout.toggleDiffStyle()}
      />
    </span>
  );
}

/** Inline blame on or off: who last changed each run of lines, after its code (Settings → Diff). */
function BlameToggle() {
  const preferences = useService(IPreferencesService);
  const isOn = useStore((s) => s.prefs.blame);
  return (
    <Tooltip label={isOn ? "Hide who changed the lines" : "Show who changed the lines"} action="blame">
      <Toggle
        aria-label="Inline blame"
        pressed={isOn}
        onPressedChange={(on) => preferences.updatePreferences({ blame: on })}
        className="flex size-6 items-center justify-center rounded-control text-ink-2 active:scale-97 hover:bg-hover hover:text-ink data-pressed:bg-selected data-pressed:text-ink"
      >
        <Blame width={16} height={16} />
      </Toggle>
    </Tooltip>
  );
}

function ViewedToggle({ file }: { file: FileDiffMetadata }) {
  const viewedMarks = useService(IViewedService);
  const viewed = useStore((s) => s.viewed.has(file.name));
  return (
    <Tooltip label={viewed ? "Mark as not viewed" : "Mark as viewed"} action="viewed">
      <Toggle
        // One box per file: the last file's mark would fade out on the next.
        key={file.name}
        pressed={viewed}
        onPressedChange={() => viewedMarks.toggleCurrentFileViewed()}
        className="group/viewed flex h-6 items-center gap-1.5 rounded-control px-1.5 text-caption font-medium text-ink-2 active:scale-97 hover:bg-hover hover:text-ink data-pressed:text-green-ink"
      >
        <span
          aria-hidden
          className="flex size-3.5 items-center justify-center rounded-chip inset-ring inset-ring-ink-3 group-data-pressed/viewed:bg-green group-data-pressed/viewed:text-page group-data-pressed/viewed:inset-ring-0"
        >
          {viewed ? <Check width={12} height={12} weight="bold" /> : null}
        </span>
        <span className="@max-xl/pane:sr-only">Viewed</span>
      </Toggle>
    </Tooltip>
  );
}
