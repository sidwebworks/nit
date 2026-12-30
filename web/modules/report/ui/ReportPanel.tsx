import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { logQuery } from "~/shared/server/query";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { setState, useStore } from "~/shared/state/state";
import { Button, buttonLook } from "~/ui/Button";
import { Switch } from "~/ui/Field";
import { OpenNewWindow } from "~/ui/icons";
import { SidePanel, SidePanelActions, SidePanelBody } from "~/ui/SidePanel";
import { detailsText, factsOf, issueUrl, type Problem, reportText, systemHere, withoutHome } from "../report";
import { Facts } from "./ErrorScreen";

/**
 * A bug report: what you say happened, and what nit adds to it, shown as it will be sent. It opens
 * GitHub's form filled in; posting it there is yours to do. From an error, ⌘K, About and the home list.
 */
export function ReportPanel() {
  const asked = useStore((s) => s.report);
  return (
    <SidePanel
      open={asked !== null}
      onOpenChange={(open) => !open && setState({ report: null })}
      title="Report a problem"
      about="Opens GitHub's form filled in. You post it there."
      width="w-[560px]"
    >
      <ReportForm about={asked?.problem ?? null} />
    </SidePanel>
  );
}

function ReportForm({ about }: { about: Problem | null }) {
  const clipboard = useService(IClipboardService);
  // The one it opened with: closing clears it while the panel is still on its way out.
  const [problem] = useState(about);
  const [what, setWhat] = useState("");
  const [withLog, setWithLog] = useState(false);
  const log = useQuery({ ...logQuery, enabled: withLog });
  const system = systemHere();
  const facts = factsOf(problem, system, navigator.userAgent);
  const lines = withLog ? (log.data?.lines ?? null) : null;
  const report = { what, details: detailsText(facts, problem?.stack, lines), system, problem };
  return (
    <>
      <SidePanelBody className="flex min-h-full flex-col">
        {/* What you write has the room: the rest is what nit adds, and stays under it. */}
        <textarea
          data-first-focus
          aria-label="What happened"
          value={what}
          onChange={(e) => setWhat(e.target.value)}
          placeholder="What you did, what you expected, and what nit did instead"
          className="block min-h-40 w-full flex-1 resize-none bg-page px-3 py-2.5 text-body text-ink outline-none placeholder:text-ink-3"
        />
        <section aria-label="Details" className="shrink-0 shadow-hairline-t">
          <h3 className="px-3 pt-2.5 text-caption font-medium text-ink-2">Sent with it</h3>
          <Facts
            facts={facts}
            more={[
              ...(problem?.stack ? [{ name: "Where it broke", text: withoutHome(problem.stack) }] : []),
              ...(lines ? [{ name: "nit's log", text: withoutHome(lines), log: true }] : []),
            ]}
          />
        </section>
        <div className="flex shrink-0 items-center gap-4 px-3 py-2.5 shadow-hairline-t">
          <div className="min-w-0 flex-1">
            <p className="text-body text-ink">Add nit's recent log</p>
            <p className={`text-caption ${log.isError ? "text-red-ink" : "text-ink-3"}`}>
              {withLog && log.isError
                ? "nit didn't answer, so its log can't be read."
                : withLog && log.data && !log.data.lines
                  ? "The log is empty."
                  : "It names your repositories and branches."}
            </p>
          </div>
          <Switch on={withLog} onChange={setWithLog} label="Add nit's recent log" />
        </div>
      </SidePanelBody>
      <SidePanelActions>
        <Button size="sm" onClick={() => clipboard.copy(reportText(report), "the report")}>
          Copy
        </Button>
        <a href={issueUrl(report)} target="_blank" rel="noreferrer" className={buttonLook("primary", "sm")}>
          Open on GitHub <OpenNewWindow width={14} height={14} />
        </a>
      </SidePanelActions>
    </>
  );
}
