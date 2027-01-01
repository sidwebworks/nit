import { openDocs } from "@docs/toc";
import { use, useId, useState } from "react";
import { MCP_AGENTS, suggestedMcpAgent } from "~/shared/lib/mcp-agents";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { Copy } from "~/ui/icons";
import { Disclosure } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { Card, Find, Row, Section } from "../controls/layout";
import { ConfigSwitch } from "../controls/Setting";

/** A command in a field: a click copies it. */
export function CopyCommand({ command }: { command: string }) {
  const clipboard = useService(IClipboardService);
  return (
    <Tooltip side="top" label="Copy the command">
      <button
        type="button"
        onClick={() => clipboard.copy(command, "the command")}
        className="group/copy flex h-7 w-full min-w-0 items-center gap-2 rounded-control bg-field px-2 text-left inset-ring inset-ring-line hover:bg-hover active:scale-97"
      >
        <span className="min-w-0 flex-1 truncate font-mono text-caption text-ink">{command}</span>
        <Copy width={14} height={14} className="shrink-0 text-ink-3 group-hover/copy:text-ink" />
      </button>
    </Tooltip>
  );
}

/** On unless set off: what the agent's tools may do on their own. */
const isNotOff = (value: unknown) => value !== false;

/**
 * nit's code tools for an agent of your own, and what those tools may do. The setup is its own
 * panel of steps, not settings rows; the switches below are what those tools may do. This doesn't
 * change how nit itself reviews.
 */
export function YourAgent() {
  const prefs = useStore((s) => s.prefs);
  const [agent, setAgent] = useState(() => suggestedMcpAgent(prefs));
  const picked = MCP_AGENTS.find((a) => a.value === agent) ?? MCP_AGENTS[0];
  if (!picked) return null;
  return (
    <>
      <Setup agent={agent} setAgent={setAgent} picked={picked} />
      <Section title="What nit's tools may do" about="In nit's own reviews and in the agent you run.">
        <Card>
          <ConfigSwitch
            on={isNotOff}
            configKey="ai.start-language-servers"
            label="Start a language server"
            doc="So callers, types and the blast radius are exact."
            more="When the agent asks about a file, nit starts the language server installed for it, for that review. Never one that runs the branch's build files (Rust, Ruby, C#, Zig) or one you added in config.toml: turn those on in Languages."
            find="lsp language server exact callers types typescript go python automatic"
          />
          <ConfigSwitch
            on={isNotOff}
            configKey="ai.fetch-sources"
            label="Fetch a dependency's source"
            doc="For a package this checkout hasn't installed."
            more="nit clones the package's repository at that version, once, into its own folder. Off, only installed packages are read."
            find="package library source clone node_modules dependency"
          />
          <ConfigSwitch
            on={isNotOff}
            configKey="ai.code-mode"
            label="Run a program over the tools"
            doc="Code mode: one call in place of many, and only what it returns in the agent's context."
            more="The agent writes JavaScript or TypeScript that calls the tools that read, in a sandbox with no files, network or timers: at most 60 calls, 4 at once, within 2 minutes."
            find="code mode execute program script javascript typescript sandbox psychoscript"
          />
          <Row
            label="What the tools answer"
            find="mcp tool review blast_radius checks diff definition references callers search source read"
          >
            <Button tone="ghost" className="-mr-1.5" onClick={() => openDocs("mcp")}>
              Read the docs
            </Button>
          </Row>
        </Card>
      </Section>
    </>
  );
}

/** The agent the setup shows, as tabs: a tab is the agent you run, not a choice nit saves. */
function AgentTabs({ agent, setAgent }: { agent: string; setAgent: (agent: string) => void }) {
  return (
    <div role="tablist" aria-label="Your agent" className="flex flex-wrap gap-1">
      {MCP_AGENTS.map((a) => (
        <button
          key={a.value}
          type="button"
          role="tab"
          aria-selected={a.value === agent}
          onClick={() => setAgent(a.value)}
          className={`rounded-control px-2 py-1 text-caption font-medium outline-none focus-visible:shadow-focus-field ${
            a.value === agent ? "bg-selected text-ink" : "text-ink-3 hover:bg-hover hover:text-ink-2"
          }`}
        >
          {a.label}
        </button>
      ))}
    </div>
  );
}

/**
 * The two commands to run, as numbered steps on their own surface rather than settings rows. Closed
 * until asked for, as it is done once; a search that finds it opens it.
 */
function Setup({
  agent,
  setAgent,
  picked,
}: {
  agent: string;
  setAgent: (agent: string) => void;
  picked: (typeof MCP_AGENTS)[number];
}) {
  const query = use(Find);
  const [isToggled, setToggled] = useState(false);
  const steps = useId();
  const isOpen = isToggled || !!query;
  const words =
    `mcp setup connect your agent add nit skills ${picked.label} ${picked.value} ${picked.add} ${picked.skill}`.toLowerCase();
  if (query && !words.includes(query)) return null;
  return (
    <section
      data-row
      aria-label="Connect your agent"
      className="mt-5 overflow-hidden rounded-card bg-surface shadow-hairline-b inset-ring inset-ring-line-soft"
    >
      <h3>
        <button
          type="button"
          aria-expanded={isOpen}
          aria-controls={steps}
          onClick={() => setToggled(!isToggled)}
          className="flex w-full items-center gap-3 rounded-card px-4 py-3 text-left outline-none hover:bg-hover focus-visible:shadow-focus-field"
        >
          <span className="min-w-0 flex-1">
            <span className="block text-body font-medium text-ink">Connect using MCP</span>
            <span className="mt-0.5 block text-caption font-normal text-pretty text-ink-3">
              Use nit's tools in the agent you code in. Set it up once.
            </span>
          </span>
          <Disclosure open={isOpen} className="text-ink-3" />
        </button>
      </h3>
      <div id={steps} hidden={!isOpen} className="border-t border-line-soft">
        <div className="border-b border-line-soft px-4 py-2">
          <AgentTabs agent={agent} setAgent={setAgent} />
        </div>
        <ol className="divide-y divide-line-soft">
          <SetupStep
            number={1}
            title={`Add nit to ${picked.label}`}
            doc={picked.byHand ? `Add this as an MCP server in ${picked.label}.` : "Run this once in a terminal."}
            command={picked.add}
          />
          <SetupStep
            number={2}
            title="Add the skills"
            doc={
              picked.skill.endsWith("--print")
                ? `Print the skills and add them to ${picked.label}'s instructions.`
                : `Install the skills where ${picked.label} reads them.`
            }
            command={picked.skill}
          />
        </ol>
      </div>
    </section>
  );
}

function SetupStep({ number, title, doc, command }: { number: number; title: string; doc: string; command: string }) {
  const clipboard = useService(IClipboardService);
  return (
    <li className="flex gap-3 px-4 py-4">
      <span
        aria-hidden
        className="flex size-6 shrink-0 items-center justify-center rounded-full bg-accent-tint font-mono text-caption font-medium text-accent-ink"
      >
        {number}
      </span>
      <div className="min-w-0 flex-1">
        <p className="text-body font-medium text-ink">{title}</p>
        <p className="mt-0.5 text-caption text-pretty text-ink-2">{doc}</p>
        <div className="mt-2.5 flex items-center gap-2 rounded-control bg-inset px-3 py-1.5 font-mono text-caption text-ink ring-1 ring-line-soft">
          <code className="min-w-0 flex-1 overflow-x-auto overscroll-x-none whitespace-nowrap">{command}</code>
          <Tooltip side="top" label="Copy the command">
            <IconButton label="Copy the command" onClick={() => clipboard.copy(command, "the command")}>
              <Copy width={14} height={14} />
            </IconButton>
          </Tooltip>
        </div>
      </div>
    </li>
  );
}
