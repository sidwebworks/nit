import { useState } from "react";
import icon from "~/assets/icon.svg";
import { ILicenseService, putLicense, useLicense } from "~/modules/ai/license-service";
import { dayOf } from "~/shared/lib/date";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import type { LicenseStatus } from "~/shared/server/nit";
import { queryClient } from "~/shared/server/query";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { Button, buttonLook } from "~/ui/Button";
import { ArrowUpRight } from "~/ui/icons";
import { Skeleton } from "~/ui/marks";
import { Tooltip } from "~/ui/Tooltip";
import { useWork } from "~/ui/use-work";
import { CheckAgain } from "./controls/CheckAgain";
import { Card, Page, Row, Section } from "./controls/layout";
import { ProTour } from "./ProTour";

/** The edition as an indicator: a dot, one word, and only the detail words can't carry. */
function edition(l: LicenseStatus): { dot: string; word: string; detail: string; tip: string } {
  const e = l.edition;
  if (e.edition === "community" && e.locked === "updates-ended")
    return {
      dot: "bg-orange",
      word: "Community",
      detail: "updates ended",
      tip: `Your subscription ended on ${dayOf(e.endedAt)}, before this version came out. Renew it to use AI features here; the versions from before keep them.`,
    };
  if (e.edition === "community") {
    const why = {
      "no-key": [
        "no key",
        "AI features need a licence key. The free trial gives you one: start it, then paste the key here.",
      ],
      "key-invalid": [
        "key inactive",
        "Dodo Payments says the key is no longer valid: a subscription that ended or is on hold, or a refund.",
      ],
      offline: ["offline", "The key couldn't be checked for 14 days. AI features return once it can."],
      unchecked: ["checking", "nit checks the key with Dodo Payments as soon as it can."],
      "clock-back": [
        "clock went back",
        "This computer's clock went back since nit last checked your key. Set the clock right, or check again online.",
      ],
    } as const;
    const [detail, tip] = why[e.locked];
    return { dot: "bg-orange", word: "Community", detail, tip };
  }
  if (e.reason === "local")
    return {
      dot: "bg-green",
      word: "Pro",
      detail: "your own build",
      tip: "A nit you built yourself asks for no licence key. A published release does.",
    };
  if (e.reason === "key") {
    const plans: Record<string, string> = { year: "yearly", lifetime: "lifetime", shared: "shared key" };
    const plan = plans[e.plan] ?? "key";
    return { dot: "bg-green", word: "Pro", detail: plan, tip: `${e.product}, checked with Dodo Payments` };
  }
  return {
    dot: "bg-green",
    word: "Pro",
    detail: `updates ended ${dayOf(e.endedAt)}`,
    tip: "Your subscription ended, and this version is yours to keep: it came out before it did. Later versions need the subscription again.",
  };
}

/** The way to a key, at the head of the page: the free trial without one, renewing with one that stopped working. */
export function TrialLink() {
  const l = useLicense();
  // Pro already, by a key or as a build of your own: nothing to start or renew.
  if (!l || l.edition.edition !== "community") return null;
  return (
    <a href={l.buy} target="_blank" rel="noreferrer" className={buttonLook("primary")}>
      {l.key ? "Renew" : "Start free trial"}
      <ArrowUpRight width={12} height={12} />
    </a>
  );
}

/**
 * nit Pro: the edition, the key (activate or deactivate this device) and Dodo's errors. Drawn
 * with the rows and card of Settings, where it is a page.
 */
export function LicenseSettings() {
  const license = useService(ILicenseService);
  const notifications = useService(INotificationService);
  const l = useLicense();
  const [key, setKey] = useState("");
  const change = useWork();
  const error = change.error ? reasonOf(change.error) || "Dodo Payments couldn't be reached." : null;
  const act = (work: () => Promise<LicenseStatus>, done: string) =>
    change.start(async () => {
      await putLicense(queryClient, await work());
      setKey("");
      notifications.info(done);
    });
  const e = l ? edition(l) : null;
  const activate = () => act(() => api.activateLicense(key.trim()), "nit Pro is on");
  return (
    <Section>
      <Card>
        <Row label="Edition" find="nit pro licence license trial community buy">
          {e ? (
            <Tooltip label={e.tip} side="top">
              <span className="flex min-w-0 items-center gap-2 text-body">
                <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${e.dot}`} />
                <span className="font-medium text-ink">{e.word}</span>
                <span className="truncate text-ink-2">{e.detail}</span>
              </span>
            </Tooltip>
          ) : (
            <output aria-label="Loading…">
              <Skeleton className="w-24" />
            </output>
          )}
          <CheckAgain onCheck={() => license.loadLicense(true)} />
        </Row>
        {l ? (
          <Row
            label="Licence key"
            doc={`A key works on a few of your devices. nit checks it once a day, sending only the key and “${l.device}”.`}
            find="nit pro license activate deactivate device"
            hint={error ? <span className="text-red">{error}</span> : undefined}
            wide={!l.key}
          >
            {l.key ? (
              <>
                <Tooltip label={`${l.key.product} on ${l.device}`} side="top">
                  <span className="min-w-0 truncate font-mono text-caption text-ink-2">•••• {l.key.last4}</span>
                </Tooltip>
                <Button
                  tone="ghost"
                  className="-mr-1.5"
                  loading={change.isWorking}
                  onClick={() => act(api.deactivateLicense, "This device no longer uses your key")}
                >
                  Deactivate
                </Button>
              </>
            ) : (
              <div className="flex min-w-0 items-center gap-1.5">
                <input
                  type="password"
                  value={key}
                  onChange={(ev) => {
                    setKey(ev.target.value);
                    change.clear();
                  }}
                  onKeyDown={(ev) => ev.key === "Enter" && key.trim() && activate()}
                  placeholder="Paste your key"
                  spellCheck={false}
                  autoComplete="off"
                  aria-label="Licence key"
                  aria-invalid={!!error}
                  className="h-7 min-w-0 flex-1 rounded-control bg-field px-2.5 font-mono text-caption text-ink inset-ring inset-ring-line outline-none placeholder:font-sans placeholder:text-body placeholder:text-ink-3 focus:shadow-focus-field"
                />
                <Button tone="secondary" loading={change.isWorking} disabled={!key.trim()} onClick={activate}>
                  Activate
                </Button>
              </div>
            )}
          </Row>
        ) : null}
      </Card>
    </Section>
  );
}

export function Pro() {
  return (
    <Page
      title="nit Pro"
      about="The AI features: co-review, questions, reading order, and nit's code tools for your own agent."
      mark={<img src={icon} alt="" width={20} height={20} className="size-5 shrink-0" />}
      action={<TrialLink />}
    >
      <ProTour />
      <LicenseSettings />
    </Page>
  );
}
