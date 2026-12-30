import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { CodeBlock, langFor } from "~/modules/highlight/ui/CodeBlock";
import { basename, dirname } from "~/shared/lib/words";
import { api } from "~/shared/server/api";
import type { Place } from "~/shared/server/nit";
import { FIXED, fileQuery } from "~/shared/server/query";
import { useStore } from "~/shared/state/state";
import { IconButton } from "~/ui/Button";
import { FileRow, MatchedLine } from "~/ui/files";
import { ArrowUpRight } from "~/ui/icons";
import { Chip } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";

/** Lines of code around a place: a few above say what it is in, the rest scroll. */
const ABOVE = 5;
const BELOW = 40;

export type PlaceGroup = { title: string; hint?: string; places: readonly Place[] };

export const placeKey = (l: Place) => `${l.path}:${l.line}:${l.col}`;

const filesOf = (places: readonly Place[]) => [...Map.groupBy(places, (l) => l.path)];

/** The places in the order the list draws them, which is the order the arrow keys walk. */
export const inOrder = (groups: readonly PlaceGroup[]) =>
  groups.flatMap((g) => filesOf(g.places).flatMap(([, places]) => places));

/** Every whole-word use of a name in a line. */
export function usesOf(text: string, name: string | null): [number, number][] {
  if (!name) return [];
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return [...text.matchAll(new RegExp(`(?<![\\w$])${escaped}(?![\\w$])`, "g"))].map((m) => [
    m.index,
    m.index + name.length,
  ]);
}

/** Where a file outside the repository comes from: its package and version. */
function Outside({ of }: { of: NonNullable<Place["outside"]> }) {
  return (
    <span className="font-mono text-micro">
      {of.package ? `${of.package}${of.version ? `@${of.version}` : ""}` : "Outside this repository"}
    </span>
  );
}

function GroupTitle({ group: g }: { group: PlaceGroup }) {
  const title = (
    <h4 className="flex h-7 w-fit items-end gap-1.5 px-3.5 pb-0.5 text-micro font-medium text-ink-3">
      {g.title} <span className="tabular-nums">{g.places.length}</span>
    </h4>
  );
  return g.hint ? <Tooltip label={g.hint}>{title}</Tooltip> : title;
}

/**
 * Places in code, each under its file: a line's number, then the line with the name marked. A
 * click selects one, which the preview beside the list shows; a double-click opens it. The card
 * around it has the keyboard.
 */
export function PlaceList({
  label,
  groups,
  name,
  active,
  onSelect,
  onOpen,
}: {
  label: string;
  groups: readonly PlaceGroup[];
  name: string | null;
  active: Place | undefined;
  onSelect: (l: Place) => void;
  onOpen: (l: Place) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  const key = active && placeKey(active);
  // The selected row stays in sight as the keys move it. Only this list scrolls, not the diff.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the row is found once the new one is drawn
  useEffect(() => {
    const box = list.current?.parentElement;
    const row = list.current?.querySelector<HTMLElement>("[aria-selected=true]");
    if (!box || !row) return;
    const [r, b] = [row.getBoundingClientRect(), box.getBoundingClientRect()];
    if (r.top < b.top + 32) box.scrollTop -= b.top + 32 - r.top;
    else if (r.bottom > b.bottom - 8) box.scrollTop += r.bottom - b.bottom + 8;
  }, [key]);
  return (
    <div ref={list} role="listbox" aria-label={label}>
      {groups.map((g) =>
        g.places.length ? (
          <section key={g.title} aria-label={g.title || undefined} className="pb-1.5">
            {g.title ? <GroupTitle group={g} /> : null}
            {filesOf(g.places).map(([path, places]) => {
              const first = places[0];
              return (
                <div key={path}>
                  <FileRow
                    path={path}
                    count={places.length}
                    {...(first?.inDiff !== undefined ? { isChanged: first.inDiff } : {})}
                  >
                    {first?.outside ? <Outside of={first.outside} /> : undefined}
                  </FileRow>
                  {places.map((l) => (
                    // biome-ignore lint/a11y/useKeyWithClickEvents: the card owns the keyboard (arrows and Enter)
                    <div
                      key={placeKey(l)}
                      role="option"
                      tabIndex={-1}
                      aria-selected={placeKey(l) === key}
                      aria-label={`${basename(l.path)}:${l.line} ${l.text}`}
                      onClick={() => onSelect(l)}
                      onDoubleClick={() => onOpen(l)}
                      className="mx-1.5 flex h-6 cursor-default items-center gap-2.5 rounded-chip pr-2 text-ink-2 hover:bg-hover aria-selected:bg-selected aria-selected:text-ink"
                    >
                      <span className="w-10 shrink-0 text-right font-mono text-micro text-ink-3 tabular-nums">
                        {l.line}
                      </span>
                      <MatchedLine text={l.text} ranges={usesOf(l.text, name)} />
                      {l.removed ? <Chip>removed</Chip> : l.kind ? <Chip>{l.kind}</Chip> : null}
                    </div>
                  ))}
                </div>
              );
            })}
          </section>
        ) : null,
      )}
    </div>
  );
}

/** The code around a place: its own lines when the answer brought them, then its file's. */
function useCodeAround(loc: Place) {
  const rev = useStore((s) => s.rev);
  const file = useQuery({ ...fileQuery(rev, loc.path), enabled: !loc.outside });
  const outside = useQuery({
    queryKey: ["outside", loc.outside?.id],
    queryFn: () => api.outside(loc.outside?.id ?? 0),
    enabled: !!loc.outside,
    ...FIXED,
  });
  const q = loc.outside ? outside : file;
  const text = loc.outside
    ? (outside.data?.source ?? null)
    : ((loc.side === "deletions" ? file.data?.old : file.data?.new) ?? null);
  if (text === null)
    return {
      isWaiting: q.isPending,
      code: loc.snippet ? { source: loc.snippet, startLine: loc.snippetStart ?? loc.line } : null,
    };
  const first = loc.outside ? (outside.data?.start ?? 1) : 1;
  const start = Math.max(first, loc.line - ABOVE);
  const lines = text.split("\n").slice(start - first, loc.line - first + BELOW);
  return { isWaiting: false, code: { source: lines.join("\n"), startLine: start } };
}

/** One place's code, read in the card without leaving the line you asked from. */
export function PlacePreview({ loc, onOpen }: { loc: Place; onOpen: () => void }) {
  const { code, isWaiting } = useCodeAround(loc);
  const folder = dirname(loc.path);
  return (
    <section aria-label={`${basename(loc.path)}:${loc.line}`} className="flex min-h-0 min-w-0 flex-1 flex-col">
      <header className="flex h-8 shrink-0 items-center gap-2 pr-1 pl-3.5 text-caption">
        <span className="flex min-w-0 flex-1 items-baseline" title={loc.path}>
          {loc.outside ? null : <span className="min-w-0 shrink-[999] truncate text-ink-3">{folder}</span>}
          <span className="min-w-0 truncate font-medium text-ink">{basename(loc.path)}</span>
          <span className="shrink-0 text-ink-3 tabular-nums">:{loc.line}</span>
        </span>
        {loc.outside ? (
          <span className="shrink-0 pr-2.5 text-ink-3">
            <Outside of={loc.outside} />
          </span>
        ) : (
          <IconButton label="Open" keys="Enter" size="sm" onClick={onOpen}>
            <ArrowUpRight />
          </IconButton>
        )}
      </header>
      {code ? (
        <div key={placeKey(loc)} className="place-code min-h-0 flex-1 overflow-auto overscroll-none bg-page pt-1 pb-2">
          <CodeBlock {...code} lang={langFor(loc.path)} mark={loc.line} />
        </div>
      ) : (
        <p className="flex-1 bg-page px-3.5 py-2 text-caption text-ink-3">
          {isWaiting ? "" : "nit couldn't read this file."}
        </p>
      )}
    </section>
  );
}
