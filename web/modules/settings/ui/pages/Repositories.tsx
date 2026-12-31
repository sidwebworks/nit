import { useQuery } from "@tanstack/react-query";
import { use, useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { RepoAi, RepoEntry, SignIn } from "~/shared/server/nit";
import { queryClient, repoAiQuery, repoEntriesQuery } from "~/shared/server/query";
import type { Reviewer } from "~/shared/server/wire";
import { INotificationService } from "~/shared/services/notification-service";
import { openSettings } from "~/shared/sheets";
import { useService } from "~/shared/state/service";
import { setState } from "~/shared/state/state";
import { Button } from "~/ui/Button";
import { EmptyLine } from "~/ui/EmptyState";
import { SidePanel, SidePanelBody } from "~/ui/SidePanel";
import { Unread } from "../controls/CheckAgain";
import { Card, Find, Page, Pending, Row, Section } from "../controls/layout";

/**
 * Every `[repo."…"]` entry in config.toml, one row each: the key, what AI it sets and how many
 * language servers it turns on. A row opens its summary sheet, which links out to edit what it sets.
 */

/** Opens a repository in its drawer over Repositories; null closes it. */
const openRepo = (key: string | null) => setState({ settingsPage: "repositories", settingsDrawer: key });

/** What is written to clear an AI override: an empty `RepoAi` removes the `[repo."…".ai]` table. */
const EMPTY: RepoAi = { reviewer: null, claude: null, codex: null, nit: null, acp: null };

const REVIEWER_LABEL: Record<Reviewer, string> = {
  auto: "Default reviewer",
  nit: "API key",
  claude: "Claude Code",
  codex: "Codex",
  acp: "Another agent",
};

const reviewerOf = (ai: RepoAi) => (ai.reviewer ? REVIEWER_LABEL[ai.reviewer] : "Default reviewer");

const serversOf = (n: number) => (n === 1 ? "1 language server" : `${n} language servers`);

const summaryOf = (entry: RepoEntry) =>
  `${reviewerOf(entry.ai)} · ${entry.languageServers.length ? serversOf(entry.languageServers.length) : "No language servers"}`;

const findOf = (entry: RepoEntry) =>
  `repository ${entry.key} ${reviewerOf(entry.ai)} language servers ${entry.languageServers.join(" ")}`;

/** Whether an AI override sets anything at all, so "Remove override" is only offered when it does. */
const setsSomething = (ai: RepoAi) =>
  ai.reviewer !== null || ai.claude !== null || ai.codex !== null || ai.nit !== null || ai.acp !== null;

const join = (...xs: (string | null | undefined)[]) => xs.filter((x): x is string => !!x).join(", ");
const signLabel = (s: SignIn | null) => (s === "api-key" ? "API key" : s === "account" ? "account" : null);

/** The per-reviewer tables an override sets, as short "label: value" lines. */
const aiLines = (ai: RepoAi): { label: string; value: string }[] => {
  const lines: { label: string; value: string }[] = [];
  if (ai.claude)
    lines.push({
      label: "Claude Code",
      value: join(signLabel(ai.claude["sign-in"]), ai.claude.model, ai.claude.effort),
    });
  if (ai.codex)
    lines.push({ label: "Codex", value: join(signLabel(ai.codex["sign-in"]), ai.codex.model, ai.codex.effort) });
  if (ai.nit) lines.push({ label: "nit", value: join(ai.nit.provider, ai.nit.model, ai.nit.url, ai.nit.effort) });
  if (ai.acp)
    lines.push({ label: "Another agent", value: join(ai.acp.agent, ai.acp.command, ai.acp.model, ai.acp.effort) });
  return lines;
};

/**
 * The `[repo."…"]` entries, indexed: one row each, keyed by origin, organization or folder. Empty
 * entries (a key with no AI and no language servers) are listed too, so nothing set in config.toml
 * is hidden from the index.
 */
export function Repositories() {
  const q = useQuery(repoEntriesQuery);
  const query = use(Find);
  return (
    <Page title="Repositories" about="Per-repository settings, keyed by origin, organization or folder.">
      {q.isError ? (
        <Section>
          <Unread label="Repositories" find="repository" onCheck={() => void q.refetch()} />
        </Section>
      ) : !q.data ? (
        <Section>
          <Pending labels={["Repositories"]} />
        </Section>
      ) : q.data.repos.length === 0 ? (
        <Section>
          {/* A search finds the repositories you have, not the lack of them. */}
          <div data-row={query ? undefined : ""}>
            <EmptyLine>No per-repository settings yet. Add one under Settings → AI.</EmptyLine>
          </div>
        </Section>
      ) : (
        <Section>
          <Card>
            {q.data.repos.map((entry) => (
              <Row key={entry.key} label={entry.key} doc={summaryOf(entry)} find={findOf(entry)}>
                <Button size="sm" tone="ghost" className="-mr-1" onClick={() => openRepo(entry.key)}>
                  Details
                </Button>
              </Row>
            ))}
          </Card>
        </Section>
      )}
    </Page>
  );
}

/** One repository, in a drawer over Settings → Repositories: what it sets, and the links out to edit it. */
export function RepoDrawer({ id }: { id: string | null }) {
  const q = useQuery(repoEntriesQuery);
  // The repository stays drawn while the drawer leaves.
  const [shown, setShown] = useState(id);
  if (id !== null && id !== shown) setShown(id);
  const entry = shown ? q.data?.repos.find((r) => r.key === shown) : undefined;
  return (
    <SidePanel
      open={id !== null}
      onOpenChange={(isOpen) => !isOpen && openRepo(null)}
      title={shown ?? ""}
      width="w-[560px]"
    >
      <SidePanelBody className="px-5 pt-4 pb-6">
        {entry ? (
          <RepoBody entry={entry} />
        ) : q.data ? (
          <EmptyLine>You have no repository called {shown}.</EmptyLine>
        ) : (
          <Section>
            {q.isError ? (
              <Unread label="Repositories" find="repository" onCheck={() => void q.refetch()} />
            ) : (
              <Pending labels={["AI", "Languages"]} />
            )}
          </Section>
        )}
      </SidePanelBody>
    </SidePanel>
  );
}

function RepoBody({ entry }: { entry: RepoEntry }) {
  const notifications = useService(INotificationService);
  const remove = async () => {
    try {
      await api.saveRepoAi(entry.key, EMPTY);
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: repoEntriesQuery.queryKey }),
        queryClient.invalidateQueries({ queryKey: repoAiQuery.queryKey }),
      ]);
    } catch (e) {
      notifications.error(`Couldn't remove the override for ${entry.key}`, { why: reasonOf(e) });
    }
  };
  return (
    <>
      <Section title="AI" about="Beats the global AI table for this repository.">
        <Card>
          <Row label="Reviewer" find={`ai reviewer ${reviewerOf(entry.ai)}`}>
            <span className="text-caption text-ink-2">{reviewerOf(entry.ai)}</span>
          </Row>
          {aiLines(entry.ai).map((line) => (
            <Row key={line.label} label={line.label} find={`ai ${line.label} ${line.value}`}>
              <span className="truncate text-caption text-ink-2">{line.value || "Set"}</span>
            </Row>
          ))}
        </Card>
        <div className="mt-2.5 flex items-center gap-2">
          <Button size="sm" tone="ghost" onClick={() => openSettings("ai")}>
            Edit in AI settings
          </Button>
          {setsSomething(entry.ai) ? (
            <Button size="sm" tone="ghost" onClick={() => void remove()}>
              Remove override
            </Button>
          ) : null}
        </div>
      </Section>
      <Section title="Language servers" about="The servers that answer for this repository's languages.">
        {entry.languageServers.length ? (
          <ul data-row className="overflow-hidden rounded-card bg-surface py-1 inset-ring inset-ring-line-soft">
            {entry.languageServers.map((name) => (
              <li key={name} className="flex h-9 items-center px-3 text-body text-ink">
                {name}
              </li>
            ))}
          </ul>
        ) : (
          <div data-row>
            <EmptyLine>None — nit reads the language itself.</EmptyLine>
          </div>
        )}
        <div className="mt-2.5 flex items-center gap-2">
          <Button size="sm" tone="ghost" onClick={() => openSettings("languages")}>
            Edit in Languages
          </Button>
        </div>
      </Section>
    </>
  );
}
