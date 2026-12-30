import type { FileDiffMetadata } from "@pierre/diffs";
import { useQuery } from "@tanstack/react-query";
import { type ReactNode, useMemo, useState } from "react";
import { rows } from "~/modules/review/lines";
import { INavigationService } from "~/modules/review/navigation-service";
import { currentFileOf } from "~/modules/review/review-service";
import { ago } from "~/shared/lib/date";
import { basename, counted } from "~/shared/lib/words";
import { reasonOf } from "~/shared/server/answers";
import type { FileOwners, FilePeople } from "~/shared/server/nit";
import { filePeopleQuery, lineAuthorsQuery, ownersQuery, suggestionsQuery } from "~/shared/server/query";
import type { SuggestedFile, SuggestedReviewer, Suggestions } from "~/shared/server/repo";
import { showPane } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { EmptyLine } from "~/ui/EmptyState";
import { Clock, Users } from "~/ui/icons";
import { Disclosure, Waiting } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { isSamePerson, linesByPerson, whoOf } from "../line-authors";
import { PersonRow, PickedBar } from "./PersonRow";

/** Owners a header names before it counts the rest. */
const HEADER_OWNERS = 2;

/** "@ada, @acme/web +2": a file's owners in the room a header has. */
export function compactOwners(owners: string[]) {
  const named = owners.slice(0, HEADER_OWNERS).join(", ");
  const more = owners.length - HEADER_OWNERS;
  return more > 0 ? `${named} +${more}` : named;
}

/** What CODEOWNERS says of a file, in a line: who owns it, or why nobody does. */
export function ownersLine({ file, rule, owners }: FileOwners) {
  if (!file) return "No CODEOWNERS file.";
  if (!rule) return `No rule in ${file} matches this file.`;
  if (!owners.length) return `Unowned: ${rule} names no one.`;
  return owners.join(", ");
}

/** Why a file has nobody listed for it, and what still shows. */
export function noExperts({ folder, slow }: FilePeople["experts"]) {
  if (slow) return "git took too long to read this file's history.";
  if (folder !== null) return `New file, and no commits in ${folder || "the repository"} yet.`;
  return "git has no history for these lines.";
}

/** Why the review has nobody to suggest, and where to look instead. */
export function noSuggestions({ codeowners, slow }: Suggestions) {
  if (slow) return "git took too long to read these files' history. A file's own people still show below.";
  if (!codeowners) return "No CODEOWNERS file, and nobody else changed these files lately. A file's people show below.";
  return "Nobody but you and the change's authors owns or lately changed these files. A file's people show below.";
}

/** A person's name and, when it says something more, their GitHub login. */
const handleOf = (p: { name: string; handle: string | null }) =>
  p.handle && p.handle.toLowerCase() !== p.name.toLowerCase() ? p.handle : null;

/** Beside the code: who to ask for a review, then who wrote the lines of the file you are on. nit asks no one itself. */
export function PeoplePane() {
  const rev = useStore((s) => s.rev);
  const file = useStore((s) => (s.page === "files" && !s.browse ? currentFileOf(s) : undefined));
  return (
    <section aria-label="People" className="flex min-h-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 scrolls px-1 pb-3">
        <Group title="Suggested reviewers">
          <Suggested rev={rev} />
        </Group>
        {file ? (
          <Group title={basename(file.name)}>
            <FileAuthors rev={rev} file={file} />
          </Group>
        ) : (
          <Group title="This file">
            <EmptyLine>Open a changed file to see who wrote it.</EmptyLine>
          </Group>
        )}
      </div>
      <PickedBar />
    </section>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-3 first:mt-1">
      <h4 className="truncate px-2 pb-0.5 text-micro font-medium text-ink-3">{title}</h4>
      {children}
    </section>
  );
}

/** A read that failed, and the way to try it again. */
function Failed({ what, error, retry }: { what: string; error: unknown; retry: () => unknown }) {
  return (
    <div className="flex items-start gap-2 px-2 py-1.5">
      <p className="min-w-0 flex-1 text-caption text-ink-3">
        Couldn't read {what}: {reasonOf(error)}
      </p>
      <Button tone="secondary" size="sm" onClick={retry}>
        Try again
      </Button>
    </div>
  );
}

function Suggested({ rev }: { rev: string }) {
  const { data, error, refetch } = useQuery(suggestionsQuery(rev));
  if (error) return <Failed what="who knows these files" error={error} retry={refetch} />;
  if (!data) return <Waiting className="px-2 py-1.5 text-caption text-ink-3">Reading who changed these files</Waiting>;
  if (!data.people.length) return <EmptyLine>{noSuggestions(data)}</EmptyLine>;
  return (
    <>
      <ul aria-label="Suggested reviewers">
        {data.people.map((p: SuggestedReviewer) => (
          <SuggestedRow key={p.handle ?? p.email ?? p.name} suggested={p} />
        ))}
      </ul>
      {data.codeowners ? null : <EmptyLine>No CODEOWNERS file: these come from git history.</EmptyLine>}
      {data.slow ? <EmptyLine>git took too long to read the history: owners only.</EmptyLine> : null}
    </>
  );
}

/** Files a suggestion lists before "and N more". */
const FILES_SHOWN = 8;

/** A suggested reviewer: picked like anyone, and opened to the files that make them one. */
function SuggestedRow({ suggested: p }: { suggested: SuggestedReviewer }) {
  const [isOpen, setOpen] = useState(false);
  const navigation = useService(INavigationService);
  const more = p.files.length - FILES_SHOWN;
  const toggle = p.files.length ? (
    <IconButton
      size="sm"
      label={isOpen ? `Hide ${p.name}'s files` : `Show ${p.name}'s files`}
      aria-expanded={isOpen}
      className="mt-0.5 mr-0.5"
      onClick={() => setOpen((o) => !o)}
    >
      <Disclosure open={isOpen} />
    </IconButton>
  ) : null;
  return (
    <PersonRow
      who={whoOf(p)}
      handle={handleOf(p)}
      tag={p.team ? "Team" : undefined}
      why={p.why.join(" · ")}
      after={toggle}
    >
      {isOpen ? (
        <ul aria-label={`${p.name}'s files`} className="mb-1 ml-6">
          {p.files.slice(0, FILES_SHOWN).map((f) => (
            <li key={f.path}>
              <button
                type="button"
                onClick={() => navigation.openPath(f.path)}
                className="flex w-full min-w-0 items-center gap-2 rounded-chip px-2 py-0.5 text-left text-caption hover:bg-hover"
              >
                <span className="min-w-0 flex-1 truncate text-ink-2" title={f.path}>
                  {basename(f.path)}
                </span>
                <span className="shrink-0 text-ink-3">{fileWhy(f)}</span>
              </button>
            </li>
          ))}
          {more > 0 ? <li className="px-2 py-0.5 text-caption text-ink-3">and {more} more</li> : null}
        </ul>
      ) : null}
    </PersonRow>
  );
}

/** What a suggested reviewer has to do with a file, in a few words. */
export function fileWhy(f: SuggestedFile) {
  const changed = f.changed === null ? null : `changed ${ago(f.changed)}`;
  if (f.owned) return changed ? `owns · ${changed}` : "owns";
  return changed ?? "";
}

/**
 * Who wrote the lines of the file on screen, from blame on both sides, each with their share
 * (picked, their lines are marked in the diff); then who else keeps the file by its recent commits.
 */
function FileAuthors({ rev, file }: { rev: string; file: FileDiffMetadata }) {
  const path = file.name;
  const authors = useQuery(lineAuthorsQuery(rev, path));
  const people = useQuery(filePeopleQuery(rev, path));
  const shown = useMemo(() => (authors.data ? linesByPerson(authors.data, rows(file)) : null), [authors.data, file]);
  const owners = people.data?.owners;
  const tagOf = (role: "you" | "author" | null) => (role === "you" ? "You" : role === "author" ? "Author" : undefined);
  const wrote = (shown?.people ?? []).flatMap(({ person, lines }) => {
    const author = authors.data?.people[person];
    return author ? [{ author, lines }] : [];
  });
  // Who keeps it by its commits, and wrote none of these lines.
  const keepers = (people.data?.experts.people ?? []).filter(
    (e) => e.commits > 0 && !wrote.some((w) => isSamePerson(whoOf(w.author), whoOf(e))),
  );
  return (
    <>
      {owners ? (
        <p className="px-2 py-1 text-caption leading-5">
          <span className="mr-1.5 font-medium text-ink">Owners</span>
          <span className={owners.owners.length ? "text-ink-2" : "text-ink-3"}>{ownersLine(owners)}</span>
          {owners.rule && owners.owners.length ? <span className="ml-1.5 text-ink-3">by {owners.rule}</span> : null}
        </p>
      ) : null}
      {authors.error ? (
        <Failed what="who wrote these lines" error={authors.error} retry={authors.refetch} />
      ) : !shown ? (
        <Waiting className="px-2 py-1.5 text-caption text-ink-3">Reading who wrote these lines</Waiting>
      ) : wrote.length ? (
        <ul aria-label="Who wrote these lines">
          {wrote.map(({ author, lines }) => (
            <PersonRow
              key={author.email}
              who={whoOf(author)}
              handle={handleOf(author)}
              tag={tagOf(author.role)}
              why={`${counted(lines, "line")} of ${shown.lines} here`}
              share={lines / shown.lines}
            />
          ))}
        </ul>
      ) : (
        <EmptyLine>
          {shown.uncommitted ? "None of these lines is committed yet." : "git has no history for these lines."}
        </EmptyLine>
      )}
      {shown?.uncommitted && wrote.length ? (
        <EmptyLine>{counted(shown.uncommitted, "line")} not committed yet.</EmptyLine>
      ) : null}
      {authors.data?.slow ? <EmptyLine>git took too long: this is part of the history.</EmptyLine> : null}
      {keepers.length ? (
        <>
          <h5 className="px-2 pt-2 pb-0.5 text-micro text-ink-3">Also keeps it</h5>
          <ul aria-label="Who keeps this file">
            {keepers.map((e) => (
              <PersonRow key={e.email} who={whoOf(e)} handle={handleOf(e)} tag={tagOf(e.role)} why={e.why} />
            ))}
          </ul>
        </>
      ) : null}
      {people.data && !people.data.experts.people.length && !wrote.length && !shown?.uncommitted ? (
        <EmptyLine>{noExperts(people.data.experts)}</EmptyLine>
      ) : null}
    </>
  );
}

/**
 * Who to ask about a file, in its header, compact: its owners from the repository's CODEOWNERS file,
 * or where none owns it, the people who changed its lines lately, with a clock so they don't read as
 * owners. A click opens the People tab beside the code, which says the rest.
 */
export function HeaderOwners({ path }: { path: string }) {
  const rev = useStore((s) => s.rev);
  const { data } = useQuery(ownersQuery(rev, path));
  const isUnowned = !!data && !data.owners.length;
  // git blames the file only when nobody owns it: the header has nothing else to say then.
  const people = useQuery({ ...filePeopleQuery(rev, path), enabled: isUnowned }).data;
  if (!data) return null;
  if (data.owners.length)
    return (
      <PeopleButton
        icon={<Users width={12} height={12} className="shrink-0" />}
        names={data.owners}
        said={`Owners, by ${data.rule} in ${data.file}: ${data.owners.join(", ")}`}
      />
    );
  const authors = (people?.experts.people ?? []).filter((e) => !e.role).map((e) => handleOf(e) ?? e.name);
  if (!authors.length) return null;
  return (
    <PeopleButton
      icon={<Clock width={12} height={12} className="shrink-0" />}
      names={authors}
      said={`${ownersLine(data)} Changed these lines lately: ${authors.join(", ")}`}
    />
  );
}

function PeopleButton({ icon, names, said }: { icon: ReactNode; names: string[]; said: string }) {
  return (
    <Tooltip label={said}>
      <button
        type="button"
        aria-label={said}
        onClick={() => showPane("people")}
        className="flex h-6 min-w-0 shrink items-center gap-1 rounded-control px-1.5 text-caption text-ink-3 hover:bg-hover hover:text-ink active:scale-97 @max-xl/pane:hidden"
      >
        {icon}
        <span className="truncate">{compactOwners(names)}</span>
      </button>
    </Tooltip>
  );
}
