import { Toast } from "@base-ui/react/toast";
import { createServiceId } from "../state/service";

/**
 * What a toast says about itself, in its `data` (`notification-service.ts`, `update-service.ts`,
 * `login-offer-service.ts`). Its kind, one of:
 * - `done` (the default): something happened; its button, if any, is a way on.
 * - `undo`: something happened, and its button undoes it, as ⌘Z does.
 * - `error`: something went wrong; drawn red, announced at once, kept longer.
 * - `question`: asks; it stays until answered, its button the thing to do, drawn filled.
 *
 * `notes` shows the release notes of the update just installed.
 */
export type ToastLook = {
  kind?: "done" | "undo" | "error" | "question";
  notes?: () => void;
};

export type ToastManager = ReturnType<typeof Toast.createToastManager>;

/** Base UI's manager drops what is said before its stack is on the page. This one keeps it until then. */
export function createToasts(): ToastManager {
  const manager = Toast.createToastManager();
  let early: (Parameters<ToastManager["add"]>[0] & { id: string })[] | undefined = [];
  return {
    ...manager,
    " subscribe": (listener) => {
      const stop = manager[" subscribe"](listener);
      const kept = early ?? [];
      early = undefined;
      for (const toast of kept) manager.add(toast);
      return stop;
    },
    add: (toast) => {
      if (!early) return manager.add(toast);
      const id = toast.id ?? `early-${early.length}`;
      early.push({ ...toast, id });
      return id;
    },
    close: (id) => {
      early = early?.filter((toast) => toast.id !== id);
      manager.close(id);
    },
  };
}

const INFO_TIMEOUT_MS = 4000;
const NOTICE_TIMEOUT_MS = 6000;
const ERROR_TIMEOUT_MS = 8000;

/** What the page tells you in a toast, and the one action you can still undo. */
export interface INotificationService {
  /**
   * Base UI's manager of the page's toasts: the toast stack reads it, and a service that keeps one
   * toast up and changes it in place (an update's progress) uses it directly.
   */
  readonly toastManager: ToastManager;
  /** Says something was done. With `undo`, the toast offers it, and ⌘Z runs it after the toast has gone. */
  info(message: string, undo?: () => void): void;
  /**
   * A toast with a button ("Open" after posting a review). `detail` is a second fact, in a smaller
   * line under the message, so the message stays one line.
   */
  notify(message: string, action?: { label: string; run: () => void }, detail?: string): void;
  /**
   * Something went wrong: shown longer, with a warning mark, wrapped instead of cut off. `why` goes
   * under it; with `again`, the toast offers to try again.
   */
  error(message: string, more?: { why?: string; again?: () => void }): void;
  /** Closes that error, whatever it gave as why: you are trying again some other way. */
  retractError(message: string): void;
  readonly canUndo: boolean;
  /** Runs the last undoable action and closes its toast. */
  undoLast(): void;
}

export const INotificationService = createServiceId<INotificationService>("notificationService");

export class NotificationService implements INotificationService {
  private lastUndo: (() => void) | null = null;
  private lastUndoToastId: string | null = null;
  private readonly errorsShown = new Map<string, { message: string; id: string }>();

  constructor(readonly toastManager: ToastManager = createToasts()) {}

  get canUndo() {
    return this.lastUndo !== null;
  }

  info(message: string, undo?: () => void) {
    if (undo) this.lastUndo = undo;
    const id = this.toastManager.add({
      title: message,
      timeout: INFO_TIMEOUT_MS,
      actionProps: undo ? { children: "Undo", onClick: () => this.undoLast() } : undefined,
      data: { kind: undo ? "undo" : "done" } satisfies ToastLook,
    });
    if (undo) this.lastUndoToastId = id;
  }

  notify(message: string, action?: { label: string; run: () => void }, detail?: string) {
    this.toastManager.add({
      title: message,
      description: detail,
      timeout: NOTICE_TIMEOUT_MS,
      actionProps: action ? { children: action.label, onClick: action.run } : undefined,
    });
  }

  error(message: string, { why, again }: { why?: string; again?: () => void } = {}) {
    // Still on screen: a second copy of it says nothing new.
    const said = `${message} ${why ?? ""}`;
    if (this.errorsShown.has(said)) return;
    // Read out at once, not after what's being said now (Base UI's assertive region).
    const id: string = this.toastManager.add({
      onRemove: () => {
        if (this.errorsShown.get(said)?.id === id) this.errorsShown.delete(said);
      },
      title: message,
      description: why,
      actionProps: again
        ? {
            children: "Try again",
            onClick: () => {
              this.retractError(message);
              again();
            },
          }
        : undefined,
      timeout: ERROR_TIMEOUT_MS,
      priority: "high",
      data: { kind: "error" } satisfies ToastLook,
    });
    this.errorsShown.set(said, { message, id });
  }

  retractError(message: string) {
    for (const [said, shown] of this.errorsShown) {
      if (shown.message !== message) continue;
      // Forgotten before it has left the screen: failing the same way again is news.
      this.errorsShown.delete(said);
      this.toastManager.close(shown.id);
    }
  }

  undoLast() {
    const undo = this.lastUndo;
    this.lastUndo = null;
    if (this.lastUndoToastId) this.toastManager.close(this.lastUndoToastId);
    this.lastUndoToastId = null;
    undo?.();
  }
}

/** Copying text, and saying so. */
export interface IClipboardService {
  /** Copies `text` and says "Copied `what`" in a toast, or that it couldn't: for a menu, which closes. */
  copy(text: string, what: string): void;
  /** Copies `text` and says nothing: for a button that shows it copied itself. False if it couldn't. */
  write(text: string): Promise<boolean>;
}

export const IClipboardService = createServiceId<IClipboardService>("clipboardService");

/** What the service needs from the browser, so a test can give its own. */
export type ClipboardEnvironment = {
  writeText(text: string): Promise<void>;
  /** The older way to copy, for embedded browsers that refuse clipboard-write permission. */
  copyByCommand(text: string): boolean;
};

export const browserClipboardEnvironment = (): ClipboardEnvironment => ({
  writeText: (text) => navigator.clipboard.writeText(text),
  copyByCommand: (text) => {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.cssText = "position:fixed;opacity:0;pointer-events:none";
    document.body.append(area);
    area.select();
    const isCopied = document.execCommand("copy");
    area.remove();
    return isCopied;
  },
});

export class ClipboardService implements IClipboardService {
  constructor(
    private readonly notifications: INotificationService,
    private readonly environment: ClipboardEnvironment,
  ) {}

  copy(text: string, what: string) {
    void this.write(text).then((isCopied) =>
      isCopied
        ? this.notifications.info(`Copied ${what}`)
        : this.notifications.error("Couldn't copy to the clipboard."),
    );
  }

  write(text: string) {
    return this.environment.writeText(text).then(
      () => true,
      () => this.environment.copyByCommand(text),
    );
  }
}

/**
 * A notification nit's server couldn't hand to the system (none on this machine, or turned off
 * for nit there), shown by an open tab with the browser's own: only where you allowed it in
 * Settings, Notifications, and only while this tab isn't the window you are in. Every open tab
 * hears it, so it carries one tag: the browser shows it once.
 */
export function showInBrowser(note: { title: string; body: string; to: string }) {
  if (typeof Notification === "undefined" || Notification.permission !== "granted" || document.hasFocus()) return;
  const shown = new Notification(note.title, { body: note.body, tag: `nit:${note.title}:${note.to}` });
  shown.onclick = () => {
    window.focus();
    if (location.pathname !== note.to) location.assign(note.to);
    shown.close();
  };
}
