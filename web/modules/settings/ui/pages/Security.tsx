import { useQuery } from "@tanstack/react-query";
import { ISecurityService } from "~/modules/security/security-service";
import { queryClient, securityScannersQuery } from "~/shared/server/query";
import { useService } from "~/shared/state/service";
import { getState } from "~/shared/state/state";
import { SETTINGS } from "../../settings-defs";
import { Unread } from "../controls/CheckAgain";
import { Card, Page, Pending, Section, useSettingsRepo } from "../controls/layout";
import { ConfigSwitch, Setting } from "../controls/Setting";

/** On unless set off. */
const isNotOff = (value: unknown) => value !== false;

/**
 * What a review's security scan shows: the least severe finding, and GitHub's alerts on a pull
 * request. The scanners themselves are plugins, turned on and off and installed under Plugins.
 */
export function Security() {
  const { review } = useSettingsRepo();
  const q = useQuery(securityScannersQuery(review));
  const security = useService(ISecurityService);
  const github = q.data?.scanners.find((s) => s.source === "github");
  // Settings changed what a scan shows: the review's scan, if there is one, starts again with it.
  const changed = () => {
    void queryClient.invalidateQueries({ queryKey: securityScannersQuery(review).queryKey });
    if (getState().security) void security.load();
  };
  return (
    <Page
      title="Security"
      about="Each review is scanned for vulnerable dependencies, secrets and risky code. The scanners are plugins: turn them on, or see how to install them, in Plugins."
    >
      {q.isError ? (
        <Section>
          <Unread label="Findings" find="security findings github alerts" onCheck={() => void q.refetch()} />
        </Section>
      ) : !q.data ? (
        <Section>
          <Pending labels={["Show findings from", "GitHub alerts"]} />
        </Section>
      ) : (
        <Section title="Findings">
          <Card>
            <Setting def={SETTINGS.securitySeverity} />
            {github?.key ? (
              <ConfigSwitch
                on={isNotOff}
                configKey={github.key}
                label="GitHub alerts"
                doc="Dependabot and code scanning alerts for the changed files, on a review with a pull request."
                more="nit reads them with your GitHub sign-in. Code scanning needs its security_events scope: gh auth refresh -s security_events."
                find="github dependabot code scanning alerts security"
                after={changed}
              />
            ) : null}
          </Card>
        </Section>
      )}
    </Page>
  );
}
