import { Dialog } from "@base-ui/react/dialog";
import type { SearchState, WTerm } from "@wterm/dom";
import { GhosttyCore } from "@wterm/ghostty";
import wasmPath from "@wterm/ghostty/ghostty-vt.wasm?url";
import { Terminal, type TerminalHandle } from "@wterm/react";
import { useDeferredValue, useEffect, useRef, useState } from "react";
import { disposableTimeout } from "~/shared/lib/async";
import { counted } from "~/shared/lib/words";
import { Button, IconButton } from "./Button";
import { ArrowDown, Check, Copy, Enlarge, NavArrowDown, NavArrowUp, Search, Xmark } from "./icons";
import { Spinner } from "./marks";

/**
 * A log in a real terminal (wterm on Ghostty's VT core): colours, cursor moves and progress lines
 * draw as the program meant them, selection and find work on its DOM text, and only the rows on
 * screen stay in the DOM. The same viewer everywhere a log is shown.
 */
export type LogViewerStatus = "connecting" | "streaming" | "done" | "error";

/** A Ghostty terminal core shared by the viewer; null until its WASM loads. */
function useTerminalCore(scrollbackBytes: number): GhosttyCore | null {
  const [core, setCore] = useState<GhosttyCore | null>(null);
  useEffect(() => {
    let live = true;
    GhosttyCore.load({ wasmPath, scrollbackLimit: scrollbackBytes }).then(
      (loaded) => {
        if (live) setCore(loaded);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [scrollbackBytes]);
  return core;
}

/** Whether the terminal is scrolled up from its end: wterm follows output until someone scrolls up. */
function useFollow(el: HTMLElement | null) {
  const [away, setAway] = useState(false);
  const awayRef = useRef(false);
  const node = useRef<HTMLElement | null>(null);
  useEffect(() => {
    node.current = el;
    if (!el) return;
    const onScroll = () => {
      const off = el.scrollHeight - el.scrollTop - el.clientHeight > 24;
      awayRef.current = off;
      setAway(off);
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, [el]);
  const jump = () => {
    const at = node.current;
    if (at) at.scrollTop = at.scrollHeight;
  };
  return { away, awayRef, jump };
}

/** The browser's clipboard, when the caller doesn't bring nit's own. */
const copyText = async (text: string): Promise<boolean> => {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
};

export function LogViewer({
  lines,
  status = "done",
  emptyLabel = "Nothing logged yet.",
  title = "Log",
  expandable = true,
  className = "",
  copy = copyText,
}: {
  lines: readonly string[];
  status?: LogViewerStatus;
  emptyLabel?: string;
  /** What the enlarged view is called. */
  title?: string;
  /** Offers the log in a large dialog; off inside that dialog. */
  expandable?: boolean;
  className?: string;
  /** Copies plain text and says whether it did: nit's clipboard, with its fallback, from a module. */
  copy?: (text: string) => Promise<boolean>;
}) {
  const [enlarged, setEnlarged] = useState(false);
  return (
    <>
      <TerminalLog
        lines={lines}
        status={status}
        emptyLabel={emptyLabel}
        title={title}
        expandable={expandable}
        className={className}
        copy={copy}
        onEnlarge={() => setEnlarged(true)}
      />
      {expandable ? (
        <Dialog.Root open={enlarged} onOpenChange={setEnlarged}>
          <Dialog.Portal>
            <Dialog.Backdrop className="veil fixed inset-0 z-50" />
            <Dialog.Popup
              data-modal
              className="fixed top-[6vh] inset-x-0 z-50 mx-auto flex h-[84vh] w-[min(1100px,calc(100vw-32px))] flex-col overflow-hidden rounded-window bg-overlay shadow-modal outline-none pop"
            >
              <header className="flex h-9 shrink-0 items-center gap-2 px-3 shadow-hairline-b">
                <Dialog.Title className="min-w-0 flex-1 truncate text-body font-medium text-ink">{title}</Dialog.Title>
                <Dialog.Close
                  render={
                    <IconButton label="Close" keys="Esc" size="sm">
                      <Xmark />
                    </IconButton>
                  }
                />
              </header>
              <div className="min-h-0 flex-1 p-2">
                {enlarged ? (
                  <TerminalLog
                    lines={lines}
                    status={status}
                    emptyLabel={emptyLabel}
                    title={title}
                    expandable={false}
                    className="h-full"
                    copy={copy}
                  />
                ) : null}
              </div>
            </Dialog.Popup>
          </Dialog.Portal>
        </Dialog.Root>
      ) : null}
    </>
  );
}

function TerminalLog({
  lines,
  status,
  emptyLabel,
  title,
  expandable,
  className,
  copy,
  onEnlarge,
}: {
  lines: readonly string[];
  status: LogViewerStatus;
  emptyLabel: string;
  title: string;
  expandable: boolean;
  className: string;
  copy: (text: string) => Promise<boolean>;
  onEnlarge?: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const term = useRef<TerminalHandle>(null);
  const wt = useRef<WTerm | null>(null);
  // What this terminal instance already holds: a log that shrank or changed before the last line is
  // a different log, and is written again from the start.
  const shown = useRef<readonly string[]>([]);
  const [ready, setReady] = useState(false);
  // Each terminal instance onReady hands over. A remount or a late core starts empty, so what was
  // written to the last is written again.
  const [generation, setGeneration] = useState(0);
  const [searching, setSearching] = useState(false);
  const searchInput = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<SearchState | null>(null);
  const deferredQuery = useDeferredValue(query);
  const [el, setEl] = useState<HTMLElement | null>(null);
  const { away, awayRef, jump } = useFollow(el);
  const [missed, setMissed] = useState(0);
  const awayAt = useRef(0);
  const wasAway = useRef(false);
  useEffect(() => {
    if (!away) setMissed(0);
    else if (!wasAway.current) awayAt.current = lines.length;
    wasAway.current = away;
  }, [away, lines.length]);
  const core = useTerminalCore(32 << 20);

  // Write what is new. A different log starts over.
  // biome-ignore lint/correctness/useExhaustiveDependencies: generation is the trigger: a new terminal instance is written from the first line.
  useEffect(() => {
    const t = term.current;
    if (!ready || !t) return;
    const prior = shown.current;
    const kept = lines.length >= prior.length && prior.every((line, i) => lines[i] === line);
    if (!kept) {
      if (prior.length) t.write("\x1bc\x1b[?25l");
      shown.current = [];
    }
    const from = shown.current.length;
    if (lines.length > from) {
      t.write((from > 0 ? "\r\n" : "") + lines.slice(from).join("\r\n"));
      shown.current = lines;
      if (awayRef.current) setMissed(lines.length - awayAt.current);
    }
  }, [lines, ready, generation]);

  useEffect(() => {
    const w = wt.current;
    if (!w) return;
    if (deferredQuery.trim()) w.search(deferredQuery.trim());
    else w.clearSearch();
  }, [deferredQuery]);

  useEffect(() => {
    if (!copied) return;
    const reset = disposableTimeout(() => setCopied(false), 1500);
    return () => reset.dispose();
  }, [copied]);

  useEffect(() => {
    if (searching) searchInput.current?.focus();
  }, [searching]);

  const shownLines = lines.length === 0 ? [] : lines.map(stripAnsi);
  const onCopy = () => {
    void copy(shownLines.join("\n")).then((ok) => {
      if (ok) setCopied(true);
    });
  };
  const closeSearch = () => {
    setQuery("");
    setSearching(false);
  };
  const statusCount = status === "connecting" ? 0 : lines.length;
  return (
    <div
      className={`flex min-h-0 flex-col overflow-hidden rounded-card bg-inset inset-ring inset-ring-line-soft ${className}`}
    >
      <div className="flex h-8 shrink-0 items-center gap-2 pr-1 pl-3 shadow-hairline-b">
        <StatusLabel status={status} count={statusCount} />
        <div className="ml-auto flex items-center gap-0.5">
          {searching ? (
            <div className="flex items-center gap-0.5">
              <label className="flex h-6 w-40 items-center gap-1.5 rounded-control bg-field px-2 text-ink-3 focus-within:shadow-focus-field">
                <Search width={12} height={12} className="shrink-0" />
                <input
                  ref={searchInput}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      closeSearch();
                    }
                    if (e.key === "Enter") {
                      e.preventDefault();
                      if (e.shiftKey) wt.current?.findPrevious();
                      else wt.current?.findNext();
                    }
                  }}
                  placeholder="Find in log"
                  aria-label="Find in log"
                  spellCheck={false}
                  className="min-w-0 flex-1 bg-transparent text-caption text-ink outline-none placeholder:text-ink-3"
                />
              </label>
              {found?.query ? (
                <span className="min-w-10 shrink-0 px-1 text-caption text-ink-3 tabular-nums">
                  {found.count ? found.activeIndex + 1 : 0}/{found.count}
                  {found.limited ? "+" : ""}
                </span>
              ) : null}
              <IconButton label="Previous match" size="sm" onClick={() => wt.current?.findPrevious()}>
                <NavArrowUp />
              </IconButton>
              <IconButton label="Next match" size="sm" onClick={() => wt.current?.findNext()}>
                <NavArrowDown />
              </IconButton>
              <IconButton label="Close find" size="sm" onClick={closeSearch}>
                <Xmark />
              </IconButton>
            </div>
          ) : (
            <IconButton label="Find in log" size="sm" onClick={() => setSearching(true)}>
              <Search />
            </IconButton>
          )}
          {expandable ? (
            <IconButton label="Open the log larger" size="sm" onClick={() => onEnlarge?.()}>
              <Enlarge />
            </IconButton>
          ) : null}
          <IconButton
            label={copied ? "Copied" : "Copy the log"}
            size="sm"
            disabled={lines.length === 0}
            onClick={onCopy}
          >
            {copied ? <Check /> : <Copy />}
          </IconButton>
        </div>
      </div>
      <div className="relative min-h-0 flex-1">
        {core ? (
          <Terminal
            ref={term}
            core={core}
            autoResize
            cursorBlink={false}
            aria-label={title}
            // Hidden until ready: before it, wterm draws an empty grid with a cursor.
            className={`nit-log h-full w-full ${ready ? "" : "invisible"}`}
            onReady={(w) => {
              wt.current = w;
              setEl(w.element);
              w.onSearchChange = setFound;
              w.write("\x1b[?25l");
              shown.current = [];
              setGeneration((g) => g + 1);
              setReady(true);
            }}
          />
        ) : null}
        {away ? (
          <Button size="sm" tone="secondary" className="absolute right-2 bottom-2 shadow-raised" onClick={jump}>
            <ArrowDown width={12} height={12} />
            {missed ? `${missed} new` : "Latest"}
          </Button>
        ) : null}
        {lines.length === 0 ? (
          <p className="pointer-events-none absolute inset-0 p-3 font-mono text-caption text-pretty text-ink-3">
            {emptyLabel}
          </p>
        ) : null}
      </div>
    </div>
  );
}

// Every escape sequence, not just colour: progress lines also move the cursor and erase.
// biome-ignore lint/suspicious/noControlCharactersInRegex: that is the point
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;

function stripAnsi(text: string): string {
  return text.replace(ANSI, "");
}

function StatusLabel({ status, count }: { status: LogViewerStatus; count: number }) {
  const label =
    status === "connecting" ? "Reading" : status === "streaming" ? "Live" : status === "error" ? "Failed" : "Complete";
  return (
    <span className="flex min-w-0 items-center gap-1.5 text-caption text-ink-2">
      {status === "streaming" || status === "connecting" ? (
        <Spinner className="size-3" />
      ) : (
        <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${status === "error" ? "bg-red" : "bg-green"}`} />
      )}
      <span className="shrink-0">{label}</span>
      {count > 0 ? (
        <>
          <span aria-hidden className="shrink-0 text-ink-3">
            ·
          </span>
          <span className="truncate text-ink-3 tabular-nums">{counted(count, "line")}</span>
        </>
      ) : null}
    </span>
  );
}
