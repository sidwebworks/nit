import { useQuery } from "@tanstack/react-query";
import { type MouseEvent, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import icon from "~/assets/icon.svg";
import { baseLabel } from "~/modules/review/base";
import { FROM_SOURCE, installsItself } from "~/modules/updates/offer";
import { disposableTimeout } from "~/shared/lib/async";
import { shortAgo } from "~/shared/lib/date";
import { onDom } from "~/shared/lib/event";
import { keepInSession, readSession } from "~/shared/lib/storage";
import { basename } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import { api, licenseQuery, remembered, waitingForYou } from "~/shared/server/api";
import type { AboutNit, RecentReview, WaitingPullRequest } from "~/shared/server/nit";
import { Button } from "~/ui/Button";
import { ArrowUpCircle, OpenNewWindow, Settings, Sparks } from "~/ui/icons";
import { Chip, Spinner } from "~/ui/marks";
import { useConfirm, useWork } from "~/ui/use-work";
import { Mark, RUNNING } from "./rows";

/**
 * The menu bar icon that shows this page as its panel (crates/nit/src/menubar.rs). The page tells
 * it its height in pixels, "close", or "stop" for the server; it tells the page when the panel
 * opens and closes, by calling `nitPanel`. In a browser there is no icon, and no one to tell.
 */
type InPanel = Window & {
  webkit?: { messageHandlers?: { nit?: { postMessage: (m: unknown) => void } } };
  nitPanel?: ((open: boolean) => void) | undefined;
};
const menuBarIcon = () => (window as InPanel).webkit?.messageHandlers?.nit;
const tell = (message: number | "close" | "stop") => menuBarIcon()?.postMessage(message);

/** How often an open panel reads the server again: your reviews, and what GitHub says waits for you. */
const REVIEWS_EVERY = 1000;
const WAITING_EVERY = 60_000;
/** The longest an opening panel waits for the server before it shows what it had. */
const OPENS_WITHIN = 400;
/** Kept over a reload the panel asked for itself, so the page knows it is still open. */
const STILL_OPEN = "nit-panel-open";

/** The theme the server would give a page loaded now. A page kept for days must not keep an old one. */
const theme = () =>
  api
    .bootScript()
    .then((script) => script.split("window.nitLayout=")[0])
    .catch(() => "");
const themeAtLoad = theme();

/** The most rows of each kind: the panel is a glance, and the Launchpad has the rest. */
const WAITING = 4;
const REVIEWS = 6;

const ROW =
  "flex h-8 w-full items-center gap-2 rounded-control px-2 text-left outline-none hover:bg-hover focus-visible:bg-selected";

/** One figure of the summary line: quiet while there is nothing to count. */
function Count({ n, label }: { n: number; label: string }) {
  return (
    <span className="flex items-baseline gap-1.5">
      <span className={`tabular-nums ${n ? "font-medium text-ink" : "text-ink-3"}`}>{n}</span>
      <span className="text-ink-3">{label}</span>
    </span>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-2 first:mt-0">
      <h2 className="flex h-6 items-center px-2 text-caption text-ink-3">{title}</h2>
      {children}
    </section>
  );
}

/** The rows the panel leaves out, and where they are. */
const More = ({ n }: { n: number }) =>
  n > 0 ? (
    <a href="/" data-row className={`${ROW} text-caption text-ink-3`}>
      <span className="w-4 shrink-0" />
      {n} more in nit
    </a>
  ) : null;

function ReviewRow({ r }: { r: RecentReview }) {
  // Its folder is gone: checked out again. Where that fails, its own page says why.
  const reopen = r.reopen;
  // Checking out again takes a while: a second click meanwhile doesn't ask twice.
  const { start } = useWork();
  const open = (e: MouseEvent) => {
    if (!reopen) return;
    e.preventDefault();
    start(() =>
      api.openReview(reopen, String(r.pr)).then(
        ({ id }) => location.assign(`/r/${id}/`),
        () => location.assign(`/r/${r.id}/`),
      ),
    );
  };
  return (
    <a href={`/r/${r.id}/`} onClick={open} data-row className={ROW}>
      <Mark pr={!!r.pr} live={r.open} />
      <span className="min-w-0 truncate text-body text-ink">{r.title ?? r.branch}</span>
      {r.pr ? <span className="shrink-0 text-caption text-ink-3 tabular-nums">#{r.pr}</span> : null}
      {/* A branch says where it goes and whose it is; a pull request's title and number say enough. */}
      <span className="min-w-0 flex-1 truncate text-caption text-ink-3">
        {r.title ? null : (
          <>
            <span className="text-line-strong">→</span> {baseLabel(r.base)} · {r.repo ? basename(r.repo) : r.folder}
          </>
        )}
      </span>
      {r.running ? (
        <Chip tone="accent" title={RUNNING[r.running]}>
          <Sparks width={12} height={12} />
        </Chip>
      ) : null}
      {r.drafts ? (
        <Chip tone="orange" mono title={`${r.drafts} unposted`}>
          {r.drafts}
        </Chip>
      ) : null}
      {r.running || r.drafts ? null : (
        <span className="shrink-0 text-caption text-ink-3 tabular-nums">{shortAgo(r.openedAt)}</span>
      )}
    </a>
  );
}

function WaitingRow({ pr }: { pr: WaitingPullRequest }) {
  const { isWorking: opening, start } = useWork();
  const from = `${pr.repo} · ${pr.author}${pr.draft ? " · draft" : ""}`;
  const inside = (
    <>
      <Mark pr live={!!pr.review} />
      <span className="min-w-0 flex-1 truncate text-body text-ink">{pr.title}</span>
      <span className="shrink-0 text-caption text-ink-3 tabular-nums">{opening ? "Opening…" : `#${pr.number}`}</span>
      {pr.review || pr.clone ? null : <OpenNewWindow width={12} height={12} className="shrink-0 text-ink-3" />}
    </>
  );
  // A review nit has, or GitHub's page where nit has no clone: both are links, which the
  // icon opens in your browser.
  if (pr.review || !pr.clone)
    return (
      <a href={pr.review ? `/r/${pr.review}/` : pr.url} title={from} data-row className={ROW}>
        {inside}
      </a>
    );
  const clone = pr.clone;
  // nit couldn't check it out: the pull request's own page instead.
  const open = () =>
    start(() =>
      api.openReview(clone, String(pr.number)).then(
        ({ id }) => location.assign(`/r/${id}/`),
        () => location.assign(pr.url),
      ),
    );
  return (
    <button type="button" disabled={opening} title={from} data-row onClick={open} className={ROW}>
      {inside}
    </button>
  );
}

/** A line under the update row's title, from the icon's edge inward. */
const NOTE = "mt-0.5 pl-6.5 text-caption text-ink-3";

/** What there is to know before you press, or while it runs. */
function noteOf({ isSource, isUpdating, itself }: Record<"isSource" | "isUpdating" | "itself", boolean>) {
  if (isSource) return `Built from source: ${FROM_SOURCE}`;
  if (isUpdating) return "Updating. nit restarts when it is in.";
  return itself ? "Installs itself when no AI job is running." : null;
}

/**
 * A newer nit is out: its version and the button that installs it and restarts the server (the
 * icon goes and comes back with the new one). A nit built from source is told how to update
 * itself.
 */
function Update({ about }: { about: AboutNit }) {
  const { isWorking, isDone, error, start } = useWork();
  // Taken, nit restarts and this page with it.
  const isUpdating = isWorking || isDone;
  const itself = installsItself(about);
  const isSource = about.install === "source";
  const note = noteOf({ isSource, isUpdating, itself: itself && !error });
  return (
    <div className="px-4 py-2.5 shadow-hairline-t">
      <div className="flex items-center gap-2.5">
        <ArrowUpCircle width={16} height={16} className="shrink-0 text-accent-ink" />
        <p className="min-w-0 flex-1 truncate text-body font-medium text-ink">nit {about.latest} is out</p>
        {isSource || isUpdating ? null : (
          <Button size="sm" tone={itself ? "secondary" : "primary"} onClick={() => start(api.update)}>
            {itself ? "Update now" : "Update"}
          </Button>
        )}
      </div>
      {note ? <p className={NOTE}>{note}</p> : null}
      {error && !note ? (
        <p className={`${NOTE} text-red-ink`}>{reasonOf(error) || "nit couldn't start the update."}</p>
      ) : null}
    </div>
  );
}

/** Stops the server, on a second click: the first asks. */
function Stop() {
  const { isAsking, press } = useConfirm({ isBrief: true });
  return (
    <Button
      size="sm"
      tone="ghost"
      className={isAsking ? "text-red hover:text-red" : "font-normal text-ink-3"}
      onClick={() => press(() => tell("stop"))}
    >
      {isAsking ? "Stop nit's server?" : "Stop"}
    </Button>
  );
}

/** What the panel shows, read while it is open (`isOpen`) and not at all while it is closed. */
function useReads(inPanel: boolean, isOpen: boolean) {
  const reviews = useQuery({
    ...remembered,
    refetchOnWindowFocus: !inPanel,
    // Asked every second, since the Launchpad has no live channel; give it one if more than a panel wants it.
    refetchInterval: isOpen ? REVIEWS_EVERY : false,
  });
  const waiting = useQuery({
    ...waitingForYou,
    refetchOnWindowFocus: !inPanel,
    refetchInterval: isOpen ? WAITING_EVERY : false,
  });
  const license = useQuery({
    ...licenseQuery,
    refetchOnWindowFocus: !inPanel,
  });
  // A newer nit, as the server last found it: asked as the panel opens.
  const about = useQuery({
    queryKey: ["about"],
    queryFn: () => api.about(),
    staleTime: 60_000,
    refetchOnWindowFocus: !inPanel,
  });
  return { reviews, waiting, license, about };
}

/**
 * The icon says the panel is opening: read the server again, then say the height, which is what
 * shows the panel. So it never opens on what was true the last time it was open. The height is said
 * again each time what is in it changes.
 */
function usePanel(
  content: RefObject<HTMLDivElement | null>,
  { reviews, waiting, license, about }: ReturnType<typeof useReads>,
  setOpen: (isOpen: boolean) => void,
) {
  const [opened, setOpened] = useState(0);
  const isReady = reviews.isFetched && license.isFetched;
  const refetchReviews = reviews.refetch;
  const refetchWaiting = waiting.refetch;
  const refetchLicense = license.refetch;
  const refetchAbout = about.refetch;
  useEffect(() => {
    const page = window as InPanel;
    keepInSession(STILL_OPEN, null);
    page.nitPanel = (nowOpen) => {
      setOpen(nowOpen);
      if (!nowOpen) return;
      void refetchWaiting();
      void refetchLicense();
      void refetchAbout();
      const show = () => setOpened((n) => n + 1);
      const late = disposableTimeout(show, OPENS_WITHIN);
      void Promise.all([refetchReviews(), themeAtLoad, theme()]).then(([, was, now]) => {
        late.dispose();
        if (!was || !now || was === now) return show();
        keepInSession(STILL_OPEN, "1");
        location.reload();
      });
    };
    return () => {
      page.nitPanel = undefined;
    };
  }, [refetchReviews, refetchWaiting, refetchLicense, refetchAbout, setOpen]);
  useLayoutEffect(() => {
    if (opened && content.current) tell(content.current.offsetHeight);
  }, [opened, content]);

  // Once there is something to draw.
  useLayoutEffect(() => {
    const el = content.current;
    if (!el || !isReady) return;
    const say = () => tell(el.offsetHeight);
    say();
    const watching = new ResizeObserver(say);
    watching.observe(el);
    return () => watching.disconnect();
  }, [isReady, content]);
  return isReady;
}

/** The arrows walk the rows, as on the Launchpad; Enter is the row's own. */
function useRowKeys(content: RefObject<HTMLDivElement | null>) {
  useEffect(() => {
    const keys = onDom(window, "keydown", (e) => {
      if (e.key === "ArrowDown" || e.key === "j") focusRow(content.current, 1);
      else if (e.key === "ArrowUp" || e.key === "k") focusRow(content.current, -1);
      else if (e.key === "Escape") tell("close");
      else return;
      e.preventDefault();
    });
    return () => keys.dispose();
  }, [content]);
}

function focusRow(content: HTMLElement | null, by: 1 | -1) {
  const rows = [...(content?.querySelectorAll<HTMLElement>("[data-row]") ?? [])];
  const at = rows.indexOf(document.activeElement as HTMLElement);
  const next = at < 0 ? (by > 0 ? 0 : -1) : (at + by) % rows.length;
  rows.at(next)?.focus();
}

/**
 * Your settings can follow the system's light or dark, which the page reads as it loads
 * (theme-boot.js): when the system changes, load again.
 */
function useSystemTheme(isOpen: boolean) {
  useEffect(() => {
    const scheme = matchMedia("(prefers-color-scheme: light)");
    const again = () => {
      if (isOpen) keepInSession(STILL_OPEN, "1");
      location.reload();
    };
    scheme.addEventListener("change", again);
    return () => scheme.removeEventListener("change", again);
  }, [isOpen]);
}

/** What's running, then what has comments to post, then what's open in a tab, then the most recent. */
const rank = (r: RecentReview) => {
  if (r.running) return 0;
  if (r.drafts) return 1;
  return r.open ? 2 : 3;
};

/**
 * nit from the menu bar (macOS), a page of its own (menubar.html) so it loads little: what the
 * Launchpad shows, at a glance. The edition, what is
 * waiting, running and unposted, the pull requests that ask for your review and the reviews you
 * were last in. Every row opens in your browser.
 */
export function MenuBar() {
  // The page is loaded with the icon and kept: it reads the server while its panel is open, and
  // not at all while it is closed. In a browser tab it is always open.
  const inPanel = !!menuBarIcon();
  const [isOpen, setOpen] = useState(() => !inPanel || readSession(STILL_OPEN) === "1");
  const reads = useReads(inPanel, isOpen);
  const content = useRef<HTMLDivElement>(null);
  const isReady = usePanel(content, reads, setOpen);
  useRowKeys(content);
  useSystemTheme(isOpen);
  if (!isReady) return null;

  const { reviews, waiting, license, about } = reads;
  const edition = license.data?.edition.edition;
  return (
    <main className="h-full overflow-y-auto overscroll-y-none bg-page select-none">
      <div ref={content}>
        <header className="flex h-12 items-center gap-2.5 px-4">
          <img src={icon} alt="" width={24} height={24} className="size-6 shrink-0 rounded-control" />
          <h1 className="flex min-w-0 flex-1 items-baseline gap-1.5 text-reading font-medium text-ink">
            nit
            <span className="text-caption font-normal text-ink-3 tabular-nums">{reviews.data?.version}</span>
          </h1>
          {/* GitHub is slow to say what waits for you: the panel is drawn without it, and this turns until it has. */}
          {waiting.isPending ? <Spinner className="text-ink-3" /> : null}
          {edition ? (
            <Chip tone={edition === "pro" ? "accent" : "neutral"}>{edition === "pro" ? "Pro" : "Community"}</Chip>
          ) : null}
        </header>

        {about.data?.latest ? <Update about={about.data} /> : null}

        {reviews.isError ? (
          <p className="px-4 py-3 text-caption text-ink-3 shadow-hairline-t">
            nit can't list your reviews: {reviews.error.message}
          </p>
        ) : (
          <Lists
            reviews={(reviews.data?.reviews ?? []).filter((r) => !r.archived)}
            prs={waiting.data?.pullRequests ?? []}
          />
        )}

        <footer className="flex h-11 items-center gap-0.5 pr-2.5 pl-4 shadow-hairline-t">
          <a
            href="/"
            className="inline-flex h-6 items-center rounded-control bg-surface px-2 text-caption font-medium text-ink shadow-raised hover:wash-hover active:scale-97"
          >
            Open nit
          </a>
          <span className="flex-1" />
          <Stop />
          <a
            href="/settings"
            aria-label="Settings"
            title="Settings"
            className="flex size-7 items-center justify-center rounded-control text-ink-2 hover:bg-hover hover:text-ink"
          >
            <Settings width={16} height={16} />
          </a>
        </footer>
      </div>
    </main>
  );
}

function Lists({ reviews, prs }: { reviews: RecentReview[]; prs: Parameters<typeof WaitingRow>[0]["pr"][] }) {
  if (!reviews.length && !prs.length)
    return (
      <div className="px-4 py-4 shadow-hairline-t">
        <p className="text-body font-medium text-ink">No reviews yet</p>
        <p className="text-caption text-ink-3">Start one from a repository, on a branch with changes.</p>
        <code className="mt-2.5 inline-block rounded-control bg-field px-2 py-1 font-mono text-caption text-ink-2 inset-ring inset-ring-line">
          cd your-repo && nit
        </code>
      </div>
    );
  const recent = [...reviews].sort((a, b) => rank(a) - rank(b) || b.openedAt - a.openedAt);
  const running = reviews.filter((r) => r.running).length;
  const unposted = reviews.reduce((n, r) => n + r.drafts, 0);
  return (
    <>
      {/* Nothing waiting, running or unposted is said by saying nothing. */}
      {prs.length || running || unposted ? (
        <div className="flex h-9 items-center gap-4 px-4 text-caption shadow-hairline-t">
          <Count n={prs.length} label="waiting" />
          <Count n={running} label="running" />
          <Count n={unposted} label="unposted" />
        </div>
      ) : null}
      <div className="px-2 py-1.5 shadow-hairline-t">
        {prs.length ? (
          <Section title="Waiting for your review">
            {prs.slice(0, WAITING).map((pr) => (
              <WaitingRow key={pr.url} pr={pr} />
            ))}
            <More n={prs.length - WAITING} />
          </Section>
        ) : null}
        {recent.length ? (
          <Section title="Reviews">
            {recent.slice(0, REVIEWS).map((r) => (
              <ReviewRow key={r.id} r={r} />
            ))}
            <More n={recent.length - REVIEWS} />
          </Section>
        ) : null}
      </div>
    </>
  );
}
