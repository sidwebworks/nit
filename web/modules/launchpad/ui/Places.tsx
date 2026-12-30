import { openDocs } from "@docs/toc";
import { Link } from "@tanstack/react-router";
import { type ReactNode, useState } from "react";
import icon from "~/assets/icon.svg";
import { UpdateBadge } from "~/modules/updates/ui/UpdateBadge";
import { setState } from "~/shared/state/state";
import { AppWindow, Archive, Book, Bug, Clock, Copy, Folder, Inbox, Settings, Stack, Undo } from "~/ui/icons";
import { type MenuItem, RightClick } from "~/ui/Menu";
import { Disclosure, NAV_ITEM, SIDEBAR, Spinner } from "~/ui/marks";
import { Select } from "~/ui/Select";
import { Kbd, Tooltip } from "~/ui/Tooltip";
import { type Entry, isIn, type Place, type Queue, repoName, repositoriesOf } from "../entries";

const QUEUES: { show: Queue; name: string; icon: ReactNode }[] = [
  { show: "review", name: "For review", icon: <Inbox /> },
  { show: "open", name: "Open now", icon: <AppWindow /> },
  { show: "earlier", name: "Earlier", icon: <Clock /> },
  { show: "archived", name: "Archived", icon: <Archive /> },
];

/** What a place is called: the list's title, and its row in the sidebar. */
export const nameOf = ({ show, repo }: Place, all: Entry[]) =>
  QUEUES.find((q) => q.show === show)?.name ?? (repo ? repoName(repo, all) : "All reviews");

const HEAD =
  "group/head mt-3 flex h-7 shrink-0 items-center gap-1 rounded-control px-2 text-left text-caption text-ink-3 outline-none hover:text-ink-2 focus-visible:shadow-focus-field";

/** Everything, each queue and each repository, with how many rows it has; at the foot, the docs, Settings and nit's version. */
export function Places({
  all,
  listed,
  archived,
  folded,
  place,
  asking,
  version,
  onGo,
  onLeave,
  onArchive,
  onFold,
  onArchiveReviews,
  onCopy,
}: {
  all: Entry[];
  /** Those of them in no archived repository: what every place but a repository's own holds. */
  listed: Entry[];
  /** The repositories you archived. */
  archived: string[];
  /** The repositories are folded to their heading. */
  folded: boolean;
  place: Place;
  /** GitHub hasn't answered yet, so how many wait for you isn't known. */
  asking: boolean;
  version: string | undefined;
  onGo: (place: Place) => void;
  /** A link to another place was followed. */
  onLeave: () => void;
  onArchive: (repo: string, isArchived: boolean) => void;
  onFold: (folded: boolean) => void;
  /** Every review of a repository that isn't running. */
  onArchiveReviews: (repo: string) => void;
  onCopy: (path: string) => void;
}) {
  const [showsArchived, setShowsArchived] = useState(false);
  const known = repositoriesOf(all);
  const isArchived = (repo: string) => archived.includes(repo);
  const repos = known.filter((r) => !isArchived(r.repo));
  const away = known.filter((r) => isArchived(r.repo));
  const total = (of: Place) => listed.filter((e) => isIn(e, of)).length;
  const queues = QUEUES.filter((q) => q.show !== "archived" || place.show === "archived" || total(q));
  const row = (of: Place, name: string, mark: ReactNode, end: ReactNode, title?: string, look = "") => (
    <Link
      key={`${of.show ?? ""} ${of.repo ?? ""}`}
      to="/"
      search={of}
      // Every place is this page: what it shows is here already.
      preload={false}
      activeOptions={{ exact: true, includeSearch: true }}
      title={title}
      onClick={onLeave}
      className={`${NAV_ITEM} ${look}`}
    >
      {mark}
      <span className="min-w-0 flex-1 truncate">{name}</span>
      <span className="shrink-0 text-caption text-ink-3 tabular-nums group-hover/repo:opacity-0 group-has-[:focus-visible]/repo:opacity-0">
        {end}
      </span>
    </Link>
  );
  /** A repository: its count gives way to the button that archives it, or brings it back, while you point at it. */
  const repository = (r: (typeof known)[number]) => {
    const label = isArchived(r.repo) ? "Bring back" : "Archive";
    return (
      <div key={r.repo} data-repo={r.repo} className="group/repo relative flex flex-col">
        {row({ repo: r.repo }, r.name, <Folder />, r.total, r.repo, isArchived(r.repo) ? "text-ink-3" : "")}
        <Tooltip label={label} side="right">
          <button
            type="button"
            aria-label={`${label} ${r.name}`}
            onClick={() => onArchive(r.repo, !isArchived(r.repo))}
            className="absolute inset-y-0.5 right-1 flex w-6 items-center justify-center rounded-control text-ink-3 opacity-0 outline-none group-hover/repo:opacity-100 hover:bg-hover hover:text-ink focus-visible:opacity-100 focus-visible:shadow-focus-field active:scale-97 [&_svg]:size-4"
          >
            {isArchived(r.repo) ? <Undo /> : <Archive />}
          </button>
        </Tooltip>
      </div>
    );
  };
  const menu = (target: Element): MenuItem[] | null => {
    const repo = target.closest<HTMLElement>("[data-repo]")?.dataset["repo"];
    if (!repo) return null;
    const reviews = all.flatMap((e) => (e.kind === "review" && e.repo === repo ? [e.review] : []));
    const folder = reviews[0]?.root;
    return [
      isArchived(repo)
        ? { label: "Bring back", icon: <Undo />, run: () => onArchive(repo, false) }
        : { label: "Archive repository", icon: <Archive />, run: () => onArchive(repo, true) },
      ...(reviews.some((r) => !r.archived && !r.running)
        ? [{ label: "Archive its reviews", icon: <Archive />, run: () => onArchiveReviews(repo) }]
        : []),
      null,
      ...(folder ? [{ label: "Copy path", icon: <Copy />, run: () => onCopy(folder) }] : []),
    ];
  };
  // Folded, the one whose reviews you are reading still shows where you are.
  const inView = folded ? repos.filter((r) => r.repo === place.repo) : repos;
  const awayInView = away.filter((r) => (showsArchived && !folded) || r.repo === place.repo);
  const value = place.show ?? (place.repo ? `repo:${place.repo}` : "all");
  return (
    <aside className={SIDEBAR}>
      <header className="flex h-7 shrink-0 items-center gap-2 px-1.5 @[720px]/frame:mb-2.5">
        <img src={icon} alt="" width={20} height={20} className="size-5 shrink-0" />
        <h1 className="text-body font-semibold text-ink @max-[720px]/frame:sr-only">nit</h1>
      </header>
      <div className="min-w-0 @[720px]/frame:hidden">
        <Select
          label="Reviews shown"
          value={value}
          options={[
            { value: "all", label: "All reviews" },
            ...queues.map((q) => ({ value: q.show as string, label: q.name })),
            ...repos.map((r) => ({ value: `repo:${r.repo}`, label: r.name })),
            ...away.map((r) => ({ value: `repo:${r.repo}`, label: `${r.name} (archived)` })),
          ]}
          onChange={(v) => {
            if (v.startsWith("repo:")) return onGo({ repo: v.slice(5) });
            const show = queues.find((q) => q.show === v)?.show;
            onGo(show ? { show } : {});
          }}
        />
      </div>
      <nav
        aria-label="Reviews shown"
        className="flex min-h-0 flex-1 flex-col gap-px overflow-y-auto overscroll-y-none @max-[720px]/frame:hidden"
      >
        {row({}, "All reviews", <Stack />, total({}) || null)}
        {queues.map((q) =>
          row(
            { show: q.show },
            q.name,
            q.icon,
            q.show === "review" && asking ? <Spinner /> : total({ show: q.show }) || null,
          ),
        )}
        {known.length ? (
          <RightClick resolve={menu} className="flex flex-col gap-px">
            <button type="button" aria-expanded={!folded} onClick={() => onFold(!folded)} className={HEAD}>
              Repositories
              <Disclosure
                open={!folded}
                className={folded ? "" : "opacity-0 group-hover/head:opacity-100 group-focus-visible/head:opacity-100"}
              />
            </button>
            {inView.map(repository)}
            {away.length && !folded ? (
              <button
                type="button"
                aria-expanded={showsArchived}
                aria-label={`Archived repositories, ${away.length}`}
                onClick={() => setShowsArchived(!showsArchived)}
                className={`${NAV_ITEM} text-ink-3`}
              >
                <Archive />
                <span className="flex min-w-0 flex-1 items-center gap-1">
                  Archived <Disclosure open={showsArchived} className="size-3!" />
                </span>
                <span className="shrink-0 text-caption tabular-nums">{away.length}</span>
              </button>
            ) : null}
            {awayInView.map(repository)}
          </RightClick>
        ) : null}
      </nav>
      <div className="ml-auto flex shrink-0 items-center gap-px @[720px]/frame:mt-2 @[720px]/frame:ml-0 @[720px]/frame:flex-col @[720px]/frame:items-stretch">
        <button type="button" onClick={() => openDocs()} className={NAV_ITEM}>
          <Book />
          <span className="min-w-0 flex-1 truncate @max-[720px]/frame:sr-only">Docs</span>
          <span className="-mr-1 @max-[720px]/frame:hidden">
            <Kbd k="F1" quiet />
          </span>
        </button>
        <button type="button" onClick={() => setState({ report: { problem: null } })} className={NAV_ITEM}>
          <Bug />
          <span className="min-w-0 flex-1 truncate @max-[720px]/frame:sr-only">Report a problem</span>
        </button>
        <Link to="/settings" className={NAV_ITEM}>
          <Settings />
          <span className="min-w-0 flex-1 truncate @max-[720px]/frame:sr-only">Settings</span>
          <span className="-mr-1 @max-[720px]/frame:hidden">
            <Kbd k="Mod+," quiet />
          </span>
        </Link>
        <div className="flex shrink-0 items-center justify-between gap-2 text-caption text-ink-3 tabular-nums @[720px]/frame:h-7 @[720px]/frame:px-2">
          <span className="@max-[720px]/frame:hidden">nit {version}</span>
          <UpdateBadge />
        </div>
      </div>
    </aside>
  );
}
