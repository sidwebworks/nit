import { Cause, Data, Deferred, Effect, Exit, Option, Tracer } from "effect";
import { createElement } from "react";
import { Disposable, MutableDisposable } from "~/shared/lib/lifecycle";
import { type PluginRun, reasonOf } from "~/shared/server/answers";
import type { api, FinishedSpan } from "~/shared/server/api";
import type { PluginInfo, PluginLogLine } from "~/shared/server/nit";
import type { Action, IActionRegistry } from "~/shared/services/action-registry";
import { createServiceId, type IStore } from "~/shared/state/service";
import { PuzzlePiece } from "~/ui/icons";

/** Each plugin's command running now, or the one that failed, by plugin: one place in the status bar each. */
export type PluginRuns = Record<string, PluginRun>;

export type PluginsServer = Pick<typeof api, "plugins" | "runPlugin" | "pluginLog" | "turnPluginOn" | "reportSpans">;

/** A plugin's command ended without doing it: what its span ends with. */
export class PluginFailed extends Data.TaggedError("PluginFailed")<{ kind: string; message: string }> {}

/**
 * Your plugins' commands: in the palette and on their keys, run on nit's server. How each goes is
 * said in the status bar, where a fault stays until it's dealt with (`ui/PluginStatus.tsx`).
 *
 * Each run is one `Plugins.run` span, from the key to the run's end, with its progress as span
 * events. The server's run joins the span's trace (`traceparent`), so `nit --debug` prints the
 * span beside every line the run logged and every effect it had, under one trace id.
 */
export interface IPluginsService {
  /** Asks for your plugins and offers their commands. */
  load(): Promise<void>;
  /** Runs a command; settles when the run ends. */
  run(command: string): Promise<void>;
  /** A run's news from the live connection. */
  handleEvent(run: PluginRun): void;
  /** The plugin's last command again. */
  retry(plugin: string): void;
  dismiss(plugin: string): void;
  /** `review` is the one to ask through, for Settings on its own page; the page's review for none. */
  turnOn(plugin: string, review?: string | null): Promise<void>;
  log(plugin: string, review?: string | null): Promise<PluginLogLine[]>;
}

export const IPluginsService = createServiceId<IPluginsService>("pluginsService");

/** Runs whose end is kept for a span that hasn't asked yet: news can beat the answer that started it. */
const ENDINGS_KEPT = 50;

const cancelled = (run: PluginRun): PluginRun => ({ ...run, state: "cancelled", progress: null, fault: null });

export class PluginsService extends Disposable implements IPluginsService {
  private readonly actions = this.register(new MutableDisposable());
  /** What a command is called, for a run the server never started. */
  private named = new Map<string, { label: string; title: string }>();
  /** How runs ended, by id: news of one running, arriving late, is old. */
  private readonly endings = new Map<string, PluginRun>();
  /** The spans of runs started here, until they end. */
  private readonly spans = new Map<
    string,
    { span: Tracer.Span; ended: Deferred.Deferred<PluginRun>; run: PluginRun }
  >();
  private readonly tracer: Tracer.Tracer;
  private readonly runCommand: (command: string) => Effect.Effect<PluginRun, unknown>;
  private disposed = false;

  constructor(
    private readonly state: IStore<{ pluginRuns: PluginRuns }>,
    private readonly server: PluginsServer,
    private readonly registry: Pick<IActionRegistry, "registerActions">,
  ) {
    super();
    this.tracer = reportingTracer((span) => void this.server.reportSpans([span]).catch(() => {}));
    const service = this;
    this.runCommand = Effect.fn("Plugins.run")(function* (command: string) {
      const plugin = command.split(".")[0];
      yield* Effect.annotateCurrentSpan({ "plugin.name": plugin, "plugin.command": command });
      const span = yield* Effect.currentSpan;
      const { run } = yield* service.server
        .runPlugin(command, `00-${span.traceId}-${span.spanId}-01`)
        .pipe(Effect.tapError((error) => Effect.sync(() => service.putUnsent(command, reasonOf(error)))));
      yield* Effect.annotateCurrentSpan("plugin.run", run.id);
      if (service.disposed) {
        const last = cancelled(run);
        yield* Effect.annotateCurrentSpan("plugin.state", last.state);
        return last;
      }
      const ended = Deferred.makeUnsafe<PluginRun>();
      service.spans.set(run.id, { span, ended, run });
      service.handleEvent(run);
      const last = service.endings.get(run.id) ?? (yield* Deferred.await(ended));
      service.spans.delete(run.id);
      yield* Effect.annotateCurrentSpan("plugin.state", last.state);
      if (last.state === "failed") {
        const kind = last.fault?.kind ?? "failed";
        yield* Effect.annotateCurrentSpan("plugin.fault", kind);
        return yield* new PluginFailed({ kind, message: last.fault?.message ?? "" });
      }
      return last;
    });
  }

  async load() {
    const { plugins } = await this.server.plugins();
    const usable = plugins.filter((p) => p.state !== "broken" && p.state !== "disabled");
    this.named = new Map(usable.flatMap((p) => p.commands.map((c) => [c.id, { label: p.label, title: c.title }])));
    // The old ones go first: the registry refuses an id it holds.
    this.actions.clear();
    this.actions.value = this.registry.registerActions(usable.flatMap((p) => actionsOf(p, (id) => this.run(id))));
  }

  async run(command: string) {
    // How it went is in the status bar and on the span: nobody waits on it to throw.
    await Effect.runPromiseExit(this.runCommand(command).pipe(Effect.withTracer(this.tracer)));
  }

  override dispose() {
    if (this.disposed) return;
    this.disposed = true;
    for (const { ended, run } of this.spans.values()) {
      Deferred.doneUnsafe(ended, Effect.succeed(cancelled(run)));
    }
    this.spans.clear();
    this.endings.clear();
    this.actions.clear();
    super.dispose();
  }

  handleEvent(run: PluginRun) {
    if (this.disposed) return;
    const traced = this.spans.get(run.id);
    // Its span ends whatever the status bar shows.
    if (run.state !== "running") {
      this.ended(run);
      if (traced) Deferred.doneUnsafe(traced.ended, Effect.succeed(run));
    } else if (traced && run.progress) traced.span.event("progress", nanosNow(), { text: run.progress });
    const now = this.state.get().pluginRuns[run.plugin];
    // A newer run of the plugin is shown: this one's news changes nothing there.
    if (now && now.id !== run.id && now.startedAt > run.startedAt) return;
    if (run.state === "running") {
      if (!this.endings.has(run.id)) this.put(run);
      return;
    }
    if (run.state === "failed") this.put(run);
    else this.dismiss(run.plugin);
  }

  retry(plugin: string) {
    const run = this.state.get().pluginRuns[plugin];
    if (run) void this.run(run.command);
  }

  dismiss(plugin: string) {
    this.state.set(({ pluginRuns }) => {
      const { [plugin]: _, ...rest } = pluginRuns;
      return { pluginRuns: rest };
    });
  }

  async turnOn(plugin: string, review?: string | null) {
    await this.server.turnPluginOn(plugin, review);
    this.dismiss(plugin);
  }

  async log(plugin: string, review?: string | null) {
    return (await this.server.pluginLog(plugin, review)).lines;
  }

  private ended(run: PluginRun) {
    this.endings.set(run.id, run);
    if (this.endings.size > ENDINGS_KEPT) this.endings.delete(this.endings.keys().next().value ?? "");
  }

  /** Not started, or no answer: said in the plugin's place like any fault, never as a toast. */
  private putUnsent(command: string, reason: string) {
    if (this.disposed) return;
    const plugin = command.split(".")[0] ?? command;
    const named = this.named.get(command);
    this.put({
      id: `unsent:${command}`,
      plugin,
      label: named?.label ?? plugin,
      command,
      title: named?.title ?? command,
      state: "failed",
      startedAt: Date.now(),
      traceId: "",
      progress: null,
      fault: { kind: "failed", message: reason, retryAt: null },
    });
  }

  private put(run: PluginRun) {
    if (this.disposed) return;
    this.state.set(({ pluginRuns }) => ({ pluginRuns: { ...pluginRuns, [run.plugin]: run } }));
  }
}

const nanosNow = () => BigInt(Date.now()) * 1_000_000n;

/** Effect's spans, each handed to `report` as it ends. */
export const reportingTracer = (report: (span: FinishedSpan) => void) =>
  Tracer.make({ span: (options) => new ReportingSpan(options, report) });

class ReportingSpan extends Tracer.NativeSpan {
  constructor(
    options: ConstructorParameters<typeof Tracer.NativeSpan>[0],
    private readonly report: (span: FinishedSpan) => void,
  ) {
    super(options);
  }

  override end(endTime: bigint, exit: Exit.Exit<unknown, unknown>) {
    super.end(endTime, exit);
    this.report({
      name: this.name,
      traceId: this.traceId,
      spanId: this.spanId,
      parentSpanId: Option.getOrNull(Option.map(this.parent, (p) => p.spanId)),
      durationMs: Number(endTime - this.startTime) / 1e6,
      failure: Exit.isFailure(exit) ? reasonOf(Cause.squash(exit.cause)) : null,
      attributes: Object.fromEntries(this.attributes),
    });
  }
}

const actionsOf = (plugin: PluginInfo, run: (command: string) => Promise<void>): Action[] =>
  plugin.commands.map((c) => ({
    id: c.id,
    label: `${plugin.label}: ${c.title}`,
    group: "Plugins",
    keys: c.keys,
    icon: createElement(PuzzlePiece, { width: 14, height: 14 }),
    run: () => void run(c.id),
  }));

/** What a fault offers to do about it. */
export type FaultFix = "retry" | "log" | "turn-on";

/** A failed run as the status bar says it: the same words and the same fix for every plugin. */
export function faultCopy(run: PluginRun): { title: string; detail: string | null; fixes: FaultFix[] } {
  const { label, title, fault } = run;
  const message = fault?.message ?? null;
  switch (fault?.kind) {
    case "offline":
      return { title: `Can't reach ${label}`, detail: message, fixes: ["retry"] };
    case "unavailable":
      return { title: `${label} isn't available`, detail: message, fixes: ["retry"] };
    case "signed_out":
      return { title: `${label} needs you to sign in`, detail: message, fixes: ["retry"] };
    case "forbidden":
      return { title: `${label} turned the key down`, detail: message, fixes: ["retry"] };
    case "not_found":
      return { title: message ?? `${title} found nothing`, detail: null, fixes: ["retry"] };
    case "rate_limited":
      return { title: `${label} is busy`, detail: message, fixes: ["retry"] };
    case "too_long":
      return { title: `${title} took too long`, detail: message, fixes: ["retry"] };
    case "stopped":
      return { title: `${label} stopped`, detail: message, fixes: ["turn-on", "log"] };
    default:
      return { title: `${title} failed`, detail: message, fixes: ["log"] };
  }
}
