import { openDocs } from "@docs/toc";
import { useHotkeys } from "@tanstack/react-hotkeys";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { getRouteApi, useNavigate } from "@tanstack/react-router";
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { ErrorScreen } from "~/modules/report/ui/ErrorScreen";
import { IUpdateService } from "~/modules/updates/update-service";
import { disposableTimeout } from "~/shared/lib/async";
import { ago } from "~/shared/lib/date";
import { noop } from "~/shared/lib/lifecycle";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { RecentReview } from "~/shared/server/nit";
import { aboutQuery, launchpadQuery, reviewMapQuery, waitingQuery } from "~/shared/server/query";
import { ILoginOfferService } from "~/shared/services/login-offer-service";
import { IClipboardService, INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { Button, ButtonKey, IconButton } from "~/ui/Button";
import { EmptyState } from "~/ui/EmptyState";
import { Field } from "~/ui/Field";
import { Archive, GitPullRequest, Inbox, Refresh, Search, Undo } from "~/ui/icons";
import { Loader } from "~/ui/Loader";
import { FRAME, PANEL, WINDOW } from "~/ui/marks";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { branchOf, type Entry, entries, fold, isIn, type Place, useHomeChoices } from "../entries";
import { useArchiving } from "../use-archiving";
import { useRefresh } from "../use-refresh";
import { EntryRow, Group } from "./ListRows";
import { useOpening } from "./open-review";
import { Peek } from "./Peek";
import { nameOf, Places } from "./Places";

const route = getRouteApi("/");

/** A row the pointer crosses again within this doesn't ask for its files again. */
const MAP_FRESH_MS = 30_000;

/** How long a preview is open before its pull request is fetched. */
const AHEAD_AFTER_MS = 300;

/** The clone and the pull request a review has to be checked out from first: a new one, or one whose folder is gone. */
function checkoutOf(e: Entry): { clone: string; number: string } | null {
  const clone = e.kind === "review" ? e.review.reopen : e.pr.review ? null : e.pr.clone;
  const number = e.kind === "review" ? e.review.pr : e.pr.number;
  return clone && number ? { clone, number: String(number) } : null;
}

/** The review of a row, when nit has one: its own, or the one made of the pull request waiting for you. */
const reviewOf = (e: Entry, known: ReadonlyMap<string, RecentReview>) =>
  e.kind === "review" ? e.review : e.pr.review ? known.get(e.pr.review) : undefined;

const idOf = (e: Entry | undefined) => (e?.kind === "review" ? e.review.id : e?.pr.review);

/** What is listed in a place: every row whose text has each word typed, or all with the older reviews folded. */
function rowsOf(here: Entry[], filter: string, unfolded: ReadonlySet<string>): Entry[] {
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  return words.length ? here.filter((e) => words.every((w) => e.text.includes(w))) : fold(here, unfolded);
}

/** The branches whose older reviews are listed too. */
function useUnfolded() {
  const [unfolded, setUnfolded] = useState<ReadonlySet<string>>(new Set());
  const toggle = (branch: string) =>
    setUnfolded((was) => {
      const now = new Set(was);
      if (!now.delete(branch)) now.add(branch);
      return now;
    });
  return { unfolded, toggle };
}

/**
 * The row you are on, by what it is: the list is read again while you look at it, and a pull
 * request that arrives above must not put another under your Enter.
 */
function useActiveRow(shown: Entry[]) {
  const [key, setKey] = useState<string | null>(null);
  // The row last shown active, so one that leaves the list (archived) hands its place to the next.
  const [lastAt, setLastAt] = useState(0);
  const found = shown.findIndex((e) => e.key === key);
  const at = found !== -1 ? found : key === null ? 0 : Math.min(lastAt, Math.max(0, shown.length - 1));
  if (at !== lastAt) setLastAt(at);
  return { at, setKey };
}

/**
 * What the preview shows of the row you are on, and of the ones the arrows go to next, asked for
 * before you ask: the preview then comes up whole, not its files a frame after the rest.
 */
function useNearMaps(shown: Entry[], at: number) {
  const queryClient = useQueryClient();
  const near = [at - 1, at, at + 1].flatMap((i) => idOf(shown[i]) ?? []).join(" ");
  useEffect(() => {
    for (const id of near.split(" ").filter(Boolean))
      void queryClient.query({ ...reviewMapQuery(id), staleTime: MAP_FRESH_MS }).catch(noop);
  }, [near, queryClient]);
}

/**
 * While you read what a pull request says, its commits are fetched, so opening it has less to wait
 * for. Not for one the arrows only pass.
 */
function useFetchedAhead(previewed: Entry | undefined) {
  const ahead = previewed && checkoutOf(previewed);
  const clone = ahead?.clone;
  const number = ahead?.number;
  useEffect(() => {
    if (!clone || !number) return;
    const settled = disposableTimeout(() => void api.openAhead(clone, number).catch(noop), AHEAD_AFTER_MS);
    return () => settled.dispose();
  }, [clone, number]);
}

/** nit's status as the page loads. What changes after comes on the page's connection (`ILiveService`). */
function useNews() {
  const about = useQuery(aboutQuery).data;
  const updates = useService(IUpdateService);
  const loginOffer = useService(ILoginOfferService);
  useEffect(() => {
    if (about) updates.applyStatus(about);
  }, [about, updates]);
  useEffect(() => {
    if (about) void loginOffer.offer(about);
  }, [about, loginOffer]);
}

/** Opens a row: its review at once, or first the steps of checking out what it needs. */
function useOpenEntry() {
  const notifications = useService(INotificationService);
  const queryClient = useQueryClient();
  const { opening, open: openReview, leave } = useOpening();
  const open = (e: Entry | undefined) => {
    if (!e || opening) return;
    const id = idOf(e);
    const from = checkoutOf(e);
    if (id && !from) return void location.assign(`/r/${id}/`);
    if (!from) return void (e.kind === "waiting" && window.open(e.pr.url, "_blank", "noreferrer"));
    openReview({
      ask: (onStep) => api.openReview(from.clone, from.number, onStep),
      // It is there now: its row opens it at once.
      onOpenedLate: () => {
        for (const { queryKey } of [launchpadQuery, waitingQuery]) void queryClient.invalidateQueries({ queryKey });
      },
      onFail: (err) => notifications.error(`#${from.number} didn't open`, { why: reasonOf(err), again: () => open(e) }),
    });
  };
  return { opening, open, leave };
}

const inFilter = { ignoreInputs: false } as const;

/**
 * The keyboard drives the list from anywhere on the page; typing goes to the filter, and the
 * arrows, Enter and Esc work from inside it too. The list is out of reach while a review opens over it.
 */
function useListKeys(
  input: RefObject<HTMLInputElement | null>,
  isOpening: boolean,
  on: Record<
    "next" | "previous" | "open" | "preview" | "closePreview" | "refresh" | "archive" | "clear" | "leave",
    () => void
  >,
) {
  const notifications = useService(INotificationService);
  const navigate = useNavigate();
  /** Runs it, unless the focus is on something whose own key this is. */
  const unlessOn = (selector: string, run: () => void) => (e: KeyboardEvent) => {
    if (document.activeElement?.closest(selector)) return;
    e.preventDefault();
    run();
  };
  useHotkeys(
    [
      { hotkey: "ArrowDown", callback: on.next, options: inFilter },
      { hotkey: "ArrowUp", callback: on.previous, options: inFilter },
      { hotkey: "J", callback: on.next },
      { hotkey: "K", callback: on.previous },
      // On a button or a row with the focus, Enter is its own.
      { hotkey: "Enter", callback: unlessOn("a, button", on.open), options: { ...inFilter, preventDefault: false } },
      // A row's Archive, or a button in the bar, keeps its Space.
      {
        hotkey: "Space",
        callback: unlessOn("button:not([data-open])", on.preview),
        options: { preventDefault: false },
      },
      { hotkey: "Escape", callback: on.closePreview },
      { hotkey: "Mod+Z", callback: () => notifications.undoLast() },
      { hotkey: "R", callback: on.refresh },
      { hotkey: "E", callback: on.archive },
      { hotkey: "/", callback: () => input.current?.focus() },
      { hotkey: "Mod+,", callback: () => void navigate({ to: "/settings" }), options: inFilter },
      { hotkey: "F1", callback: () => openDocs(), options: inFilter },
      { hotkey: "Escape", callback: on.clear, options: { ...inFilter, target: input } },
    ],
    { enabled: !isOpening },
  );
  useHotkeys([{ hotkey: "Escape", callback: on.leave, options: { ...inFilter, conflictBehavior: "allow" } }], {
    enabled: isOpening, // when the list's own Esc is off
  });
}

/**
 * nit's home: the pull requests waiting for you, the reviews open now, then every one nit remembers.
 * The sidebar narrows the list to a queue or a repository; a click on a row, or Space, shows the
 * review beside it, and its title opens it.
 */
export function Launchpad() {
  const clipboard = useService(IClipboardService);
  const choices = useHomeChoices();
  const reviews = useQuery(launchpadQuery);
  const waiting = useQuery(waitingQuery);
  useNews();
  const [filter, setFilter] = useState("");
  // The one the preview shows. It changes when you ask, never because the pointer passed a row.
  const [previewKey, setPreviewKey] = useState<string | null>(null);
  const { unfolded, toggle } = useUnfolded();
  const navigate = useNavigate();
  const place = route.useSearch();
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);

  const all = entries(reviews.data?.reviews ?? [], waiting.data?.pullRequests ?? [], waiting.data?.changed ?? []);
  // A repository you archived is in no list but its own.
  const { archived } = choices;
  const listed = useMemo(() => all.filter((e) => !archived.includes(e.repo)), [all, archived]);
  const known = new Map(reviews.data?.reviews.map((r) => [r.id, r]));
  const rows = useMemo(
    () =>
      rowsOf(
        (place.repo ? all : listed).filter((e) => isIn(e, place)),
        filter,
        unfolded,
      ),
    [all, listed, place, filter, unfolded],
  );
  // Every queue but the one for review is one group: its name would say the title again, and closed
  // it would leave an empty page. What you type looks in closed groups too.
  const isWhole = !!place.show && place.show !== "review";
  const closed = isWhole || filter.trim() ? NO_GROUPS : choices.closed;
  const shown = useMemo(() => rows.filter((e) => !closed.includes(e.group)), [rows, closed]);
  const { at, setKey: setActiveKey } = useActiveRow(shown);
  useNearMaps(shown, at);
  const previewed = shown.find((e) => e.key === previewKey);
  useFetchedAhead(previewed);

  // What you are looking at is read first. One whose folder is gone has nothing to read.
  const isShown = new Set(shown);
  const readable = [...shown, ...listed].flatMap((e) => {
    const r = reviewOf(e, known);
    return r && !r.reopen && (!r.archived || isShown.has(e)) ? [r.id] : [];
  });
  const refreshing = useRefresh([...new Set(readable)]);

  /** Another list comes up: it starts at its top, with nothing previewed. */
  const startOver = () => {
    setActiveKey(null);
    setPreviewKey(null);
    list.current?.scrollTo({ top: 0 });
  };
  const go = (to: Place) => {
    startOver();
    void navigate({ to: "/", search: to });
  };
  const { setRepoArchived, archiveReviews, archive } = useArchiving(all, choices, (repo) => {
    if (place.repo === repo) go({});
  });
  const { opening, open, leave } = useOpenEntry();
  const isOpening = !!opening;

  const move = (to: number) => {
    const n = shown.length;
    if (!n) return;
    const next = (to + n) % n;
    const row = shown[next];
    if (!row) return;
    setActiveKey(row.key);
    if (previewKey) setPreviewKey(row.key);
    list.current?.querySelectorAll<HTMLElement>("[data-row]")[next]?.scrollIntoView({ block: "nearest" });
  };
  useListKeys(input, isOpening, {
    next: () => move(at + 1),
    previous: () => move(at - 1),
    open: () => open(shown[at]),
    preview: () => setPreviewKey(shown[at]?.key === previewKey ? null : (shown[at]?.key ?? null)),
    closePreview: () => setPreviewKey(null),
    refresh: refreshing.refresh,
    archive: () => archive(shown[at]),
    clear: () => {
      setFilter("");
      input.current?.blur();
    },
    leave,
  });

  if (reviews.isError)
    return (
      <ErrorScreen
        error={reviews.error}
        title="nit can't list your reviews"
        actions={
          <Button tone="primary" onClick={() => reviews.refetch()}>
            Try again
          </Button>
        }
      />
    );

  const title = nameOf(place, all);
  const isEmpty = reviews.data && !all.length && !waiting.isPending;
  return (
    <>
      <main data-look="roomy" className={WINDOW} inert={isOpening}>
        <div className={FRAME}>
          <Places
            all={all}
            listed={listed}
            archived={archived}
            folded={choices.folded}
            place={place}
            asking={waiting.isPending}
            version={reviews.data?.version}
            onGo={go}
            onLeave={startOver}
            onArchive={setRepoArchived}
            onFold={choices.setFolded}
            onArchiveReviews={archiveReviews}
            onCopy={(path) => clipboard.copy(path, "the path")}
          />
          <section
            aria-label="Reviews"
            data-one-repo={place.repo ? true : undefined}
            className={`group/list @container/list flex flex-1 flex-col ${PANEL}`}
          >
            <ListHeader
              title={title}
              onBringBack={
                place.repo && archived.includes(place.repo)
                  ? () => setRepoArchived(place.repo as string, false)
                  : undefined
              }
              refreshing={refreshing}
              input={input}
              filter={filter}
              onFilter={(text) => {
                setFilter(text);
                setActiveKey(null);
              }}
            />
            {isEmpty ? (
              <EmptyState
                icon={<GitPullRequest />}
                title="No reviews yet"
                body="Start one from a repository on a branch with changes."
                facts={
                  <code className="rounded-control bg-field px-3 py-1.5 font-mono text-body text-ink-2">
                    cd your-repo && nit
                  </code>
                }
              />
            ) : rows.length ? (
              <div ref={list} className="min-h-0 flex-1 scrolls pb-4">
                {groupsOf(rows, unfolded, closed).map((g) => (
                  <Group
                    key={g.title}
                    title={g.title}
                    count={g.rows.length + g.hidden}
                    isWhole={isWhole}
                    isOpen={!closed.includes(g.title)}
                    onToggle={() => choices.toggleGroup(g.title)}
                  >
                    {g.rows.map(({ e, index }) => (
                      <EntryRow
                        key={e.key}
                        e={e}
                        review={e.kind === "waiting" ? reviewOf(e, known) : undefined}
                        active={index === at}
                        shown={e.key === previewed?.key}
                        unfolded={e.kind === "review" && unfolded.has(branchOf(e.review))}
                        onPoint={setActiveKey}
                        // Another click on the same row leaves it, so a double click doesn't flash the pane.
                        onPreview={(row) => setPreviewKey(row.key)}
                        onArchive={archive}
                        onOpen={open}
                        onToggleOlder={toggle}
                      />
                    ))}
                  </Group>
                ))}
              </div>
            ) : (
              <Nothing
                {...nothingIn({ place, all, listed, filter, title })}
                onShow={go}
                onClear={() => setFilter("")}
                onBringBack={choices.bringAllBack}
              />
            )}
          </section>
          {previewed ? (
            <section
              aria-label="The review you are on"
              className={`flex w-110 shrink-0 @max-5xl/frame:absolute @max-5xl/frame:inset-y-0 @max-5xl/frame:right-0 @max-5xl/frame:z-30 @max-5xl/frame:max-w-full @max-5xl/frame:shadow-pop ${PANEL}`}
            >
              <Peek
                entry={previewed}
                review={reviewOf(previewed, known)}
                onOpen={() => open(previewed)}
                onArchive={() => archive(previewed)}
                onClose={() => setPreviewKey(null)}
              />
            </section>
          ) : null}
        </div>
      </main>
      {opening ? (
        <Loader steps={opening.steps} since={opening.since}>
          <span className="loader-way">
            <Button tone="ghost" onClick={leave}>
              Back to the list <ButtonKey k="Escape" />
            </Button>
          </span>
        </Loader>
      ) : null}
    </>
  );
}

const NO_GROUPS: string[] = [];

/** Rows that follow each other in one group. `hidden`: its reviews that aren't drawn, counted with the rest. */
type RowGroup = { title: string; hidden: number; rows: { e: Entry; index: number }[] };

/** The rows by group, each with its place among those drawn: a `closed` group has none. */
function groupsOf(rows: Entry[], unfolded: ReadonlySet<string>, closed: string[]): RowGroup[] {
  const groups: RowGroup[] = [];
  let index = 0;
  for (const e of rows) {
    let group = groups.at(-1);
    if (!group || group.title !== e.group) {
      group = { title: e.group, hidden: 0, rows: [] };
      groups.push(group);
    }
    if (closed.includes(e.group)) group.hidden += 1;
    else group.rows.push({ e, index: index++ });
    if (e.kind === "review" && e.older && !unfolded.has(branchOf(e.review))) group.hidden += e.older;
  }
  return groups;
}

/** The list's name, the filter, and Refresh with when GitHub was last read. */
function ListHeader({
  title,
  onBringBack,
  refreshing: { refresh, isRefreshing, says },
  input,
  filter,
  onFilter,
}: {
  title: string;
  /** For a repository that is archived. */
  onBringBack?: (() => void) | undefined;
  refreshing: ReturnType<typeof useRefresh>;
  input: RefObject<HTMLInputElement | null>;
  filter: string;
  onFilter: (text: string) => void;
}) {
  const waiting = useQuery(waitingQuery);
  const failed = waiting.data?.failed ?? [];
  const when = waiting.dataUpdatedAt && !failed.length ? ago(waiting.dataUpdatedAt) : null;
  return (
    <header className="flex h-11 shrink-0 items-center gap-3 pr-3 pl-4.5 @max-[720px]/frame:px-2">
      <h2 className="min-w-0 truncate text-body font-medium text-ink @max-[720px]/frame:sr-only">{title}</h2>
      {onBringBack ? (
        <Button size="sm" onClick={onBringBack}>
          <Undo /> Bring back
        </Button>
      ) : null}
      <span className="flex-1 @max-[720px]/frame:hidden" />
      {failed.length && !isRefreshing ? (
        <Tooltip label={failed.map((f) => `${f.host}: ${f.why}`).join("\n")}>
          <span className="shrink-0 text-caption text-orange-ink">GitHub didn't answer</span>
        </Tooltip>
      ) : null}
      <output className="shrink-0 text-caption text-ink-3 tabular-nums empty:hidden @max-[720px]/frame:sr-only">
        {says}
      </output>
      <span className="flex min-w-0 items-center gap-1 @max-[720px]/frame:flex-1">
        <Field
          ref={input}
          icon={<Search width={14} height={14} />}
          value={filter}
          onChange={(e) => onFilter(e.target.value)}
          placeholder="Filter reviews"
          aria-label="Filter reviews"
          spellCheck={false}
          trailing={filter ? null : <Kbd k="/" quiet />}
          className="w-60 min-w-0 @max-[720px]/frame:flex-1"
        />
        <IconButton
          label={when ? `Refresh · read ${when}` : "Refresh"}
          keys="r"
          loading={isRefreshing}
          onClick={() => void refresh()}
        >
          <Refresh />
        </IconButton>
      </span>
    </header>
  );
}

type Way = "archived" | "bring back" | "clear" | "all";
type NothingSaid = { icon: ReactNode; says: string; action: string; way: Way };

/** Why a list is empty, and the way back to the rows there are. */
function nothingIn(of: { place: Place; all: Entry[]; listed: Entry[]; filter: string; title: string }): NothingSaid {
  const { place, all, listed, filter, title } = of;
  if (!place.show && !place.repo && all.length) {
    if (!all.some((e) => isIn(e, place)))
      return { icon: <Archive />, says: "Every review is archived", action: "Show archived", way: "archived" };
    if (!listed.some((e) => isIn(e, place)))
      return {
        icon: <Archive />,
        says: "Every repository with reviews is archived",
        action: "Bring them back",
        way: "bring back",
      };
  }
  if (filter)
    return {
      icon: <Search />,
      says: `Nothing in ${title} matches “${filter}”`,
      action: "Clear the filter",
      way: "clear",
    };
  return { icon: <Inbox />, says: `Nothing in ${title}`, action: "Show all reviews", way: "all" };
}

function Nothing({
  icon,
  says,
  action,
  way,
  onShow,
  onClear,
  onBringBack,
}: NothingSaid & { onShow: (place: Place) => void; onClear: () => void; onBringBack: () => void }) {
  const ways: Record<Way, () => void> = {
    archived: () => onShow({ show: "archived" }),
    "bring back": onBringBack,
    clear: onClear,
    all: () => onShow({}),
  };
  return <EmptyState icon={icon} title={says} actions={<Button onClick={ways[way]}>{action}</Button>} />;
}
