import { SETTINGS } from "../../../settings-defs";
import { Card, Page, Row, Section } from "../../controls/layout";
import { RepoPicker } from "../../controls/RepoPicker";
import { Setting } from "../../controls/Setting";
import { Learned } from "./Learned";

/**
 * Review Style: how co-review writes findings in a repository, the settings that shape it, and
 * what it has learned from what you did with its proposals there.
 */
export function ReviewStyle() {
  return (
    <Page
      title="Review Style"
      about="How co-review writes findings here, and what it has learned from you."
      action={<RepoPicker />}
    >
      <Section>
        <Card>
          <Setting def={SETTINGS.guided} />
          <Setting def={SETTINGS.nits} />
          <Row
            label="Project guidelines"
            doc="The reviewer follows the project's own rules."
            more="Read from the base branch, so a pull request can't rewrite them: AGENTS.md, CLAUDE.md, REVIEW.md, BUGBOT.md, .claude/rules and Copilot's instructions."
            find="agents.md claude.md review.md bugbot rules copilot cursor instructions"
          >
            {null}
          </Row>
        </Card>
      </Section>
      <Learned />
    </Page>
  );
}
