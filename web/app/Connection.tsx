import { useState } from "react";
import { IConnectionService } from "~/shared/services/connection-service";
import { IClipboardService } from "~/shared/services/notification-service";
import { useEvent, useService } from "~/shared/state/service";
import { useStore } from "~/shared/state/state";
import { Button, IconButton } from "~/ui/Button";
import { Check, Copy, Plugs } from "~/ui/icons";
import { Spinner } from "~/ui/marks";
import { StandingCard, StandingPlace } from "~/ui/StandingCard";

/**
 * nit's server stopped answering: a card where the toasts are says so on every screen, with the way
 * to start nit again, while the page keeps asking. It goes on its own once nit answers, so it has no
 * ×; toasts come in above it, and the full-page error that says the same hides it (overlays.css).
 */
export function Connection() {
  const unreachable = useStore((s) => s.unreachable);
  return <StandingPlace over>{unreachable ? <Gone /> : null}</StandingPlace>;
}

/** With nit's app here, a button starts it. Without, or when that didn't work, the command to run. */
function Gone() {
  const connection = useService(IConnectionService);
  const starting = useEvent(connection.onDidChangeStarting, () => connection.starting);
  const start = (
    <Button tone="primary" size="sm" onClick={() => connection.start()}>
      Start nit
    </Button>
  );
  if (!connection.canStart)
    return <StandingCard mark={unplugged} title="nit isn't answering" about={<RunIt />} action={<CopyCommand />} />;
  if (starting === "starting")
    return <StandingCard mark={<Spinner />} title="Starting nit" about="This goes away once it answers." />;
  // A slow start (the browser asking to open the app, a cold launch) can still be pressed again.
  if (starting === "stuck")
    return (
      <StandingCard
        mark={unplugged}
        title="nit didn't start"
        about={<RunIt />}
        action={
          <>
            <CopyCommand />
            {start}
          </>
        }
      />
    );
  return <StandingCard mark={unplugged} title="nit isn't answering" about="Still trying to reach it." action={start} />;
}

const unplugged = <Plugs width={16} height={16} className="text-orange" />;

const RunIt = () => (
  <>
    Run <code className="font-mono text-ink">nit</code> in a terminal to start it.
  </>
);

function CopyCommand() {
  const clipboard = useService(IClipboardService);
  const [copied, setCopied] = useState(false);
  return (
    <IconButton
      label={copied ? "Copied" : "Copy the command"}
      side="top"
      onClick={async () => setCopied(await clipboard.write("nit"))}
    >
      {copied ? <Check width={16} height={16} /> : <Copy width={16} height={16} />}
    </IconButton>
  );
}
