/**
 * How each coding agent is told about nit's MCP server, and how it gets the skills that teach it
 * when to reach for the tools. Shared by Settings → MCP and the Agent button in a review.
 */
export type McpAgent = {
  value: string;
  label: string;
  /** The command to add nit as an MCP server, or the server command itself for one set by hand. */
  add: string;
  skill: string;
  /** Set when the agent's own settings take a server command, rather than a command adding it. */
  byHand?: boolean;
};

export const MCP_AGENTS: McpAgent[] = [
  { value: "claude", label: "Claude Code", add: "claude mcp add nit -- nit mcp", skill: "nit mcp skill" },
  { value: "codex", label: "Codex", add: "codex mcp add nit -- nit mcp", skill: "nit mcp skill" },
  {
    value: "claude-desktop",
    label: "Claude Desktop",
    add: "nit mcp add claude-desktop",
    skill: "nit mcp skill --print",
  },
  { value: "opencode", label: "opencode", add: "nit mcp add opencode", skill: "nit mcp skill" },
  { value: "cursor", label: "Cursor", add: "nit mcp", skill: "nit mcp skill", byHand: true },
  { value: "gemini", label: "Gemini CLI", add: "nit mcp", skill: "nit mcp skill --print", byHand: true },
  { value: "other", label: "Another agent", add: "nit mcp", skill: "nit mcp skill --print", byHand: true },
];

/** The agent the reviewer setting names, so the first command shown is the one they use. */
export function suggestedMcpAgent(prefs: { reviewer: string; acpAgent?: string }): string {
  if (prefs.reviewer === "codex") return "codex";
  if (prefs.reviewer === "acp") {
    const id = (prefs.acpAgent ?? "").toLowerCase();
    if (id.includes("opencode")) return "opencode";
    if (id.includes("cursor")) return "cursor";
    if (id.includes("gemini")) return "gemini";
    if (id.includes("codex")) return "codex";
    if (id.includes("claude")) return "claude";
    return "other";
  }
  return "claude";
}
