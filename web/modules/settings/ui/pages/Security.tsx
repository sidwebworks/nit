import { useQuery } from "@tanstack/react-query";
import { ISecurityService } from "~/modules/security/security-service";
import { queryClient, securityScannersQuery } from "~/shared/server/query";
import { useService } from "~/shared/state/service";
import { getState } from "~/shared/state/state";
import { Card, Section } from "../controls/layout";
import { ConfigSwitch } from "../controls/Setting";

/** On unless set off. */
const isNotOff = (value: unknown) => value !== false;

/**
 * GitHub's alerts for the changed files of a pull request, in the GitHub plugin's drawer: setting
 * changed starts the review's scan again with it.
 */
export function GitHubAlerts({ review }: { review: string | null }) {
  const q = useQuery(securityScannersQuery(review));
  const security = useService(ISecurityService);
  const github = q.data?.scanners.find((s) => s.source === "github");
  if (!github?.key) return null;
  const changed = () => {
    void queryClient.invalidateQueries({ queryKey: securityScannersQuery(review).queryKey });
    if (getState().security) void security.load();
  };
  return (
    <Section title="Alerts" about="What GitHub finds in this pull request's changed files.">
      <Card>
        <ConfigSwitch
          on={isNotOff}
          configKey={github.key}
          label="GitHub alerts"
          doc="Dependabot and code scanning alerts for the changed files, on a review with a pull request."
          more="nit reads them with your GitHub sign-in. Code scanning needs its security_events scope: gh auth refresh -s security_events."
          find="github dependabot code scanning alerts security"
          after={changed}
        />
      </Card>
    </Section>
  );
}
