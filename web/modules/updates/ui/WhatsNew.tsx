import { useQuery } from "@tanstack/react-query";
import { lazy, Suspense } from "react";
import { reasonOf } from "~/shared/server/answers";
import { changesQuery } from "~/shared/server/query";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { Waiting } from "~/ui/marks";
import { SidePanel, SidePanelActions, SidePanelBody } from "~/ui/SidePanel";
import { IUpdateService, useOffer } from "../update-service";

const RELEASES = "https://github.com/sidwebworks/nit/releases";
const Markdown = lazy(() => import("~/modules/markdown/ui/Markdown").then((m) => ({ default: m.Markdown })));

/** What the sheet says it shows: what a newer nit brings, what changed since an update, or all. */
function heading(from: string | null, to: string, upcoming: boolean) {
  if (upcoming) return { title: `What nit ${to} brings`, about: from ? `Since nit ${from}, the version you have` : "" };
  if (from) return { title: `What's new in nit ${to}`, about: `Since nit ${from}, the version you had` };
  return { title: "What's new in nit", about: "Every release, newest first" };
}

/**
 * Release notes, from `CHANGES.md`: this nit's own after it updates, or a newer one's before it is
 * installed, with the update a click away. Opened from the update's badge, its toast once installed, About and ⌘K.
 */
export function WhatsNew() {
  const asked = useStore((s) => s.whatsNew);
  const update = useOffer();
  const updates = useService(IUpdateService);
  const q = useQuery({ ...changesQuery(asked?.to ?? null), enabled: asked !== null });
  const close = () => setState({ whatsNew: null });
  const to = asked?.to ?? q.data?.version ?? "";
  const { title, about } = heading(asked?.from ?? null, to, asked?.upcoming ?? false);
  const canInstall = asked?.upcoming && update?.latest === asked.to && update.install !== "source";
  return (
    <SidePanel
      open={asked !== null}
      onOpenChange={(open) => !open && close()}
      title={title}
      about={about}
      width="w-[560px]"
    >
      <SidePanelBody>{asked ? <Notes from={asked.from} to={asked.to} /> : null}</SidePanelBody>
      {canInstall ? (
        <SidePanelActions>
          <Button
            tone="primary"
            size="sm"
            onClick={() => {
              close();
              return updates.startUpdate();
            }}
          >
            Update and restart
          </Button>
        </SidePanelActions>
      ) : null}
    </SidePanel>
  );
}

/** The notes themselves, newest first. */
function Notes({ from, to }: { from: string | null; to: string | null }) {
  const q = useQuery(changesQuery(to));
  if (q.isPending) return <Waiting className="px-3 py-2.5 text-body">Reading the notes</Waiting>;
  if (q.isError)
    return (
      <p className="px-3 py-2.5 text-body text-ink-2">
        {reasonOf(q.error)}{" "}
        <a
          href={to ? `${RELEASES}/tag/v${to}` : RELEASES}
          target="_blank"
          rel="noreferrer"
          className="text-accent-ink underline-offset-2 hover:underline"
        >
          Read them on GitHub
        </a>
      </p>
    );
  const releases = notesBetween(releasesOf(q.data.text), from, q.data.version);
  if (!releases.length) return <p className="px-3 py-2.5 text-body text-ink-3">Nothing new since nit {from}.</p>;
  return releases.map((r) => (
    <section key={r.version} aria-label={`nit ${r.version}`}>
      {/* It stays while its notes go by, so you know whose they are. */}
      <h3 className="sticky top-0 z-10 flex h-7 items-center bg-canvas px-3 text-caption font-medium text-ink-2 tabular-nums shadow-hairline-b">
        nit {r.version}
      </h3>
      <div className="px-3 pt-2.5 pb-5 text-body text-ink">
        <Suspense fallback={<Waiting className="text-caption">Reading the notes</Waiting>}>
          <Markdown source={r.notes} />
        </Suspense>
      </div>
    </section>
  ));
}

/** One release's notes, from `CHANGES.md`: its version, and what it brings as Markdown. */
export type ReleaseNotes = { version: string; notes: string };

/** "1.10.0" is newer than "1.9.2": numbers, not text. */
export function isNewer(version: string, than: string) {
  const a = version.split(".").map(Number);
  const b = than.split(".").map(Number);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const by = (a[i] ?? 0) - (b[i] ?? 0);
    if (by) return by > 0;
  }
  return false;
}

/** The releases `CHANGES.md` has notes for, newest first, as it lists them. */
export function releasesOf(changes: string): ReleaseNotes[] {
  return changes
    .split(/^## /m)
    .slice(1)
    .map((part) => {
      const end = part.indexOf("\n");
      return { version: part.slice(0, end).trim(), notes: part.slice(end + 1).trim() };
    })
    .filter((r) => r.notes);
}

/** The releases after `from` (from the first, with none) up to `to`, newest first. */
export function notesBetween(releases: ReleaseNotes[], from: string | null, to: string) {
  return releases.filter((r) => !isNewer(r.version, to) && (from === null || isNewer(r.version, from)));
}
