import { Popover } from "@base-ui/react/popover";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { api, INTEL_ASKED, type IntelProvider } from "../../platform/api";
import { IClipboardService } from "../../platform/clipboardService";
import { LIVE } from "../../platform/query";
import { useServerSwitch } from "../../platform/useServerSwitch";
import { useService } from "../../platform/useService";
import { Download, NavArrowUp, WarningTriangle } from "../../ui/icons";
import { POPUP } from "../../ui/Menu";
import { Switch } from "../../ui/Switch";
import { Tooltip } from "../../ui/Tooltip";

/** States that change on their own: the status is asked again until they settle. */
export const MOVING = new Set<IntelProvider["state"]>(["starting", "loading", "restarting"]);

/** A state in words: for tooltips and screen readers. On screen the dot says it. */
export const STATE: Record<IntelProvider["state"], string> = {
  "not-installed": "Not installed",
  disabled: "Off for this repository",
  idle: "On, starts when first asked",
  starting: "Starting",
  loading: "Loading the project",
  ready: "Ready",
  restarting: "Restarting",
  off: "Stopped",
};

/** The same states in a few words, beside the dot on the outline's line. */
const LINE: Record<IntelProvider["state"], string> = {
  "not-installed": "not installed",
  disabled: "off",
  idle: "server on, starts when asked",
  starting: "server starting",
  loading: "loading the project",
  ready: "server ready",
  restarting: "server restarting",
  off: "server stopped",
};

const HOLLOW = "inset-ring inset-ring-ink-3";
const DOT: Record<IntelProvider["state"], string> = {
  "not-installed": HOLLOW,
  disabled: HOLLOW,
  idle: "bg-ink-3",
  starting: "animate-pulse bg-orange",
  loading: "animate-pulse bg-orange",
  ready: "bg-green",
  restarting: "animate-pulse bg-orange",
  off: "bg-red",
};

export const Dot = ({ state }: { state: IntelProvider["state"] }) => (
  <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${DOT[state]}`} />
);

/**
 * What answers go to definition, references and hover: one compact line pinned under the outline,
 * for the open file. Clicked, a popover lists every provider as one row: a dot for its state, its
 * name and version, and a switch to turn it on or off for the repository.
 */
export function IntelStatus({ path }: { path: string | undefined }) {
  const clipboard = useService(IClipboardService);
  const [open, setOpen] = useState(false);
  const status = useQuery({
    queryKey: ["intel-status", path ?? ""],
    queryFn: () => api.intelStatus(path),
    ...LIVE,
    // The last file's answer stands until this one's is in: they are mostly the same.
    placeholderData: keepPreviousData,
    // Asked again only while the popover is open or a server is on its way up.
    refetchInterval: (q) => (open || q.state.data?.providers.some((p) => MOVING.has(p.state)) ? 1500 : false),
  });
  const { refetch } = status;
  // A question may have started a server: ask again.
  useEffect(() => {
    const again = () => void refetch();
    window.addEventListener(INTEL_ASKED, again);
    return () => window.removeEventListener(INTEL_ASKED, again);
  }, [refetch]);

  const providers = status.data?.providers ?? [];
  const answering = providers.find((p) => p.id === status.data?.file?.provider);
  // The server that would answer for this file once turned on.
  const ext = path?.slice(path.lastIndexOf(".") + 1).toLowerCase() ?? "";
  const could = providers.find((p) => p.source === "lsp" && p.state === "disabled" && p.languages.includes(ext));

  // A few words beside the dot, for the line under the outline.
  const hint = !answering
    ? "No language servers configured"
    : answering.source === "lsp"
      ? LINE[answering.state]
      : could
        ? `${could.name} server off`
        : "no language server configured";

  const { flipped, failed, flip } = useServerSwitch(refetch);

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        title={
          answering
            ? `${answering.name}: ${STATE[answering.state].toLowerCase()}${could ? `. ${could.name} server is off for this repository` : ""}${answering.warning ? `. ${answering.warning}` : ""}`
            : "No language servers configured for this file"
        }
        className="flex h-9 w-full shrink-0 items-center gap-2 px-3 text-left text-caption text-ink-2 shadow-hairline-t outline-none transition-colors hover:bg-hover hover:text-ink focus-visible:bg-hover focus-visible:text-ink data-popup-open:bg-hover data-popup-open:text-ink"
      >
        <Dot state={answering?.state ?? "disabled"} />
        {answering ? <span className="shrink-0">{answering.name}</span> : null}
        <span className="min-w-0 truncate text-ink-3">{hint}</span>
        {answering?.warning ? (
          <WarningTriangle aria-label={answering.warning} width={12} height={12} className="shrink-0 text-orange" />
        ) : null}
        <NavArrowUp width={14} height={14} className="ml-auto shrink-0 text-ink-3" />
      </Popover.Trigger>
      <Popover.Portal>
        {/* As wide as the outline it opens from, less a margin: never over the code beside it. */}
        <Popover.Positioner side="top" align="center" sideOffset={6} collisionPadding={8} className="z-50">
          <Popover.Popup
            className={`max-h-[min(70vh,var(--available-height))] w-[min(320px,calc(var(--anchor-width)-16px))] overflow-y-auto p-1 @container ${POPUP}`}
          >
            <div className="flex items-baseline justify-between gap-2 px-2 pt-1 pb-1 text-micro text-ink-3">
              <Popover.Title className="shrink-0 font-medium">Language servers</Popover.Title>
              <span className="@max-[200px]:hidden">this repository</span>
            </div>
            <ul>
              {providers.map((p) => {
                const missing = p.state === "not-installed";
                const on = flipped[p.id] ?? p.enabled;
                return (
                  <li key={p.id} className="relative rounded-control px-2">
                    {/* The one answering for the open file. */}
                    {p.id === answering?.id ? (
                      <span aria-hidden className="absolute inset-y-1.5 left-0 w-0.5 rounded-full bg-accent" />
                    ) : null}
                    <div className="flex h-7 min-w-0 items-center gap-2 text-body">
                      <Tooltip
                        side="top"
                        label={[
                          STATE[p.state],
                          p.program,
                          p.languages.map((l) => (p.source === "lsp" ? `.${l}` : l)).join(" "),
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      >
                        <span className="flex min-w-0 items-center gap-2">
                          <Dot state={p.state} />
                          <span className={`truncate ${missing ? "text-ink-3" : "text-ink"}`}>{p.name}</span>
                          <span className="sr-only">{STATE[p.state]}</span>
                        </span>
                      </Tooltip>
                      {p.version ? (
                        <span className="shrink-0 font-mono text-micro text-ink-3 tabular-nums">{p.version}</span>
                      ) : null}
                      {/* A server that evaluates the branch's own build files says so before it's on;
                          one whose answers the checkout spoils says why. */}
                      {p.caution || p.warning ? (
                        <Tooltip side="top" label={[p.warning, p.caution].filter(Boolean).join(" ")}>
                          <span
                            role="img"
                            aria-label={[p.warning, p.caution].filter(Boolean).join(" ")}
                            className="flex shrink-0 text-orange"
                          >
                            <WarningTriangle width={12} height={12} />
                          </span>
                        </Tooltip>
                      ) : null}
                      <span className="ml-auto flex shrink-0 items-center">
                        {p.source !== "lsp" ? null : missing ? (
                          p.install ? (
                            <Tooltip side="top" label={`Copy: ${p.install}`}>
                              <button
                                type="button"
                                aria-label={`Copy the command that installs the ${p.name} server`}
                                onClick={() => clipboard.copy(p.install ?? "", "the install command")}
                                className="flex size-6 items-center justify-center rounded-control text-ink-3 outline-none transition active:scale-97 focus-visible:bg-selected focus-visible:text-ink hover:bg-hover hover:text-ink"
                              >
                                <Download width={14} height={14} />
                              </button>
                            </Tooltip>
                          ) : null
                        ) : (
                          <Switch
                            on={on}
                            onChange={(next) => void flip(p, next)}
                            label={`${p.name} server for this repository${p.caution ? `. ${p.caution}` : ""}`}
                          />
                        )}
                      </span>
                    </div>
                    {/* Why a switch didn't take, why a server stopped, or why one you added isn't found
                        (nit's own have a command to copy) is worth words; nothing else is. */}
                    {failed[p.id] ? (
                      <p role="alert" title={failed[p.id]} className="pb-1.5 pl-3.5 text-caption text-pretty text-red">
                        {failed[p.id]}
                      </p>
                    ) : p.state === "off" && p.note ? (
                      <p title={p.note} className="truncate pb-1.5 pl-3.5 text-caption text-red">
                        {p.note}
                      </p>
                    ) : missing && !p.install && p.note ? (
                      <p title={p.note} className="truncate pb-1.5 pl-3.5 text-caption text-ink-2">
                        {p.note}
                      </p>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
