import { Page } from "../../controls/layout";
import { TrialLink } from "../../LicenseSettings";
import { YourAgent } from "../Mcp";
import { Accounts } from "./Accounts";
import { Reviews } from "./Ai";
import { PerRepository } from "./RepoAi";

/**
 * AI and MCP, one page: the AI nit runs to review, and nit's tools in an agent you run. Each
 * section says who it is for, so a model choice in one isn't read as a setting in the other.
 */
export function AiMcp() {
  return (
    <Page
      title="AI & MCP"
      about="The AI nit runs to review, and nit's tools in the agent you code in."
      action={<TrialLink />}
    >
      <Reviews />
      <Accounts />
      <PerRepository />
      <YourAgent />
    </Page>
  );
}
