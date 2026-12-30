import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { reasonOf } from "~/shared/server/answers";
import { api } from "~/shared/server/api";
import { notificationsQuery } from "~/shared/server/query";
import { INotificationService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { Button } from "~/ui/Button";
import { Status } from "../controls/CheckAgain";
import { Card, Page, Row, Section } from "../controls/layout";
import { ConfigSwitch, useEntry } from "../controls/Setting";

/** What the system says about nit's notifications, in words, and what you can do about it. */
const REACH = {
  allowed: { tone: "bg-green", mac: "macOS shows them", other: "Your desktop shows them" },
  "not-asked": { tone: "bg-orange", mac: "macOS asks you the first time", other: "Your desktop asks the first time" },
  denied: { tone: "bg-red", mac: "Turned off for nit in System Settings", other: "Turned off for nit" },
  unavailable: {
    tone: "bg-ink-3",
    mac: "nit's app isn't running",
    other: "No notification service on this desktop",
  },
} as const;

/** Whether this browser may show nit's notifications itself, for a tab that is open. */
const browserPermission = (): NotificationPermission | "unsupported" =>
  typeof Notification === "undefined" ? "unsupported" : Notification.permission;

/** What to do about how the system stands: allow it, open its settings, or see one. */
function ReachAction({
  reach,
  mac,
  onDone,
}: {
  reach: keyof typeof REACH;
  mac: boolean;
  onDone: () => Promise<unknown>;
}) {
  const notifications = useService(INotificationService);
  // Returned, so the button shows it under way; a refusal is said here, not dropped by the button.
  const attempt = (work: () => Promise<unknown>, failed: string): Promise<void> =>
    work().then(
      () => undefined,
      (e) => notifications.error(failed, { why: reasonOf(e), again: () => void attempt(work, failed) }),
    );
  const test = async () => {
    const answer = await api.testNotification().then(
      ({ shown }) => ({ shown, why: undefined }),
      (e) => ({ shown: false, why: reasonOf(e) }),
    );
    if (!answer.shown)
      notifications.error("The test notification didn't show", {
        ...(answer.why !== undefined ? { why: answer.why } : {}),
        again: () => void test(),
      });
    void onDone();
  };
  if (reach === "denied" && mac)
    return (
      <Button size="sm" onClick={() => attempt(() => api.openSystemNotifications(), "Couldn't open System Settings")}>
        Open System Settings
      </Button>
    );
  if (reach === "not-asked")
    return (
      <Button
        size="sm"
        onClick={() => attempt(() => api.askNotifications().then(onDone), "Couldn't ask for notifications")}
      >
        Allow
      </Button>
    );
  return reach === "allowed" ? (
    <Button size="sm" onClick={() => test()}>
      Send a test
    </Button>
  ) : null;
}

/** What turns them back on, where they are off; else what they are. */
function reachDoc(reach: keyof typeof REACH, mac: boolean) {
  if (mac && reach === "denied") return "Turn on Allow notifications for nit in System Settings, Notifications.";
  // What isn't running, and how to bring it back: the state alone left nothing to do.
  if (mac && reach === "unavailable") return "nit's menu bar app shows them. To bring it back, run nit stop, then nit.";
  return "Shown by the system, with nit's name and icon. A click opens what it is about in nit.";
}

/** Where nit's notifications show: the system, or, where it can't, this browser for an open tab. */
function NotificationReach() {
  const status = useQuery(notificationsQuery);
  const s = status.data;
  if (!s) return null;
  const mac = s.os === "macos";
  const said = REACH[s.reach];
  return (
    <>
      <Row
        label={mac ? "On this Mac" : "On this device"}
        doc={reachDoc(s.reach, mac)}
        find="permission system allow os macos linux desktop"
      >
        <span className="flex items-center gap-3">
          <Status tone={said.tone} text={mac ? said.mac : said.other} />
          <ReachAction reach={s.reach} mac={mac} onDone={() => status.refetch()} />
        </span>
      </Row>
      {s.reach === "denied" || s.reach === "unavailable" ? (
        <Row
          label="In this browser"
          doc="While the system can't show them, an open nit tab shows them with the browser's own notifications."
          find="browser tab web notification permission"
        >
          <InBrowser />
        </Row>
      ) : null}
    </>
  );
}

const PERMISSION = {
  granted: { tone: "bg-green", text: "Allowed" },
  denied: { tone: "bg-red", text: "Blocked in this browser's site settings" },
  unsupported: { tone: "bg-ink-3", text: "This browser has none" },
} as const;

function InBrowser() {
  const [permission, setPermission] = useState(browserPermission);
  if (permission !== "default") return <Status {...PERMISSION[permission]} />;
  return (
    <Button
      size="sm"
      onClick={() => void Notification.requestPermission().then(() => setPermission(browserPermission()))}
    >
      Allow in this browser
    </Button>
  );
}

/**
 * What nit tells you on this device while you are away from it, and how it reaches you: one switch
 * for all of it first, where they show while it's on, then each kind, faded while it's off.
 */
export function Notifications() {
  const enabled = useEntry("notifications.enabled")?.value === true;
  return (
    <Page title="Notifications" about="What nit tells you while you're in another window, and how it reaches you.">
      <Section>
        <Card>
          <ConfigSwitch
            configKey="notifications.enabled"
            label="Show notifications"
            doc="Never while a nit page is the window in front, and each thing only once."
            find="notify alert system banner off"
          />
          {enabled ? <NotificationReach /> : null}
        </Card>
      </Section>
      <Section title="Tell me when" about={enabled ? undefined : "Turn notifications on to choose"}>
        <Card>
          <ConfigSwitch
            configKey="notifications.ai"
            label="AI work ends"
            doc="A co-review, a reading order or applying comments finished, or failed."
            find="co-review apply guide reading order job done failed"
            disabled={!enabled}
          />
          <ConfigSwitch
            configKey="notifications.review-requests"
            label="Someone asks for your review"
            doc="A pull request requests your review. nit looks every minute."
            find="pull request waiting review requested github"
            disabled={!enabled}
          />
          <ConfigSwitch
            configKey="notifications.pull-requests"
            label="Something changes on a pull request you have open"
            doc="Its checks fail, someone comments, or new commits are pushed to it."
            find="checks ci failed comments push commits github"
            disabled={!enabled}
          />
          <ConfigSwitch
            configKey="notifications.updates"
            label="A newer nit is out"
            doc="Once for each release."
            find="update upgrade release version"
            disabled={!enabled}
          />
        </Card>
      </Section>
    </Page>
  );
}
