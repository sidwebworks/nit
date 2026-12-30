import type { ReactNode } from "react";
import { Emitter, type Event } from "../lib/event";
import { Disposable, type IDisposable, toDisposable } from "../lib/lifecycle";
import { createServiceId, type ServiceAccessor, useEvent, useService } from "../state/service";

/** Something you can do from the keyboard and the palette: every action has a key, every key is discoverable. */
export type Action = {
  id: string;
  label: string;
  /** `Merge conflicts`: the merge view's own, listed apart so they don't stand before a review's. `Plugins`: your plugins' commands. */
  group: "Review" | "Navigate" | "View" | "Merge conflicts" | "Plugins";
  /** Shown in the palette and tooltips; also what the keyboard matches. */
  keys: string[];
  icon: ReactNode;
  /** Runs it, handed the services (an action is data, so it can't ask for them itself). */
  run: (services: ServiceAccessor) => void;
  when?: (services: ServiceAccessor) => boolean;
  /**
   * What it acts on, which a screen over the code hides: the diff in front of you (a file opened
   * outside the review has nothing to comment on either), or the line the cursor is on.
   */
  needs?: "diff" | "cursor";
  /**
   * Where else it runs. The merge view has its own keys (its group's), a review with nothing in it
   * no file: of the review's, only what is about the page itself. `pages`: its key works on the
   * Overview and Commits too, which have no code on screen.
   */
  alsoIn?: readonly ("merge" | "empty" | "pages")[];
  /**
   * Its key is one the browser has a use for (⌘[ goes Back, out of nit), so it stays taken where
   * the action can't act, and says this instead.
   */
  whenOff?: string;
  /** Keyboard-only helpers (moving the cursor) stay out of the palette. */
  hidden?: boolean;
  /**
   * What can't be taken back asks first: in the palette, the first Enter turns the row into this
   * question and the second runs it.
   */
  confirm?: string;
};

/**
 * Every action the page offers, in the order they were registered: the keyboard, the palette and
 * the shortcuts sheet read them here, whoever registered them.
 */
export interface IActionRegistry {
  readonly onDidChange: Event<void>;
  readonly actions: readonly Action[];
  /** Adds these actions; disposing the result takes them away again. */
  registerActions(actions: readonly Action[]): IDisposable;
}

export const IActionRegistry = createServiceId<IActionRegistry>("actionRegistry");

export class ActionRegistry extends Disposable implements IActionRegistry {
  private readonly didChange = this.register(new Emitter<void>());
  readonly onDidChange = this.didChange.event;
  private registered: readonly Action[] = [];

  get actions() {
    return this.registered;
  }

  registerActions(actions: readonly Action[]) {
    const ids = new Set(this.registered.map((a) => a.id));
    const repeated = actions.find((a) => ids.has(a.id));
    if (repeated) throw new Error(`An action "${repeated.id}" is registered already.`);
    this.registered = [...this.registered, ...actions];
    this.didChange.fire();
    return toDisposable(() => {
      const gone = new Set(actions);
      this.registered = this.registered.filter((a) => !gone.has(a));
      this.didChange.fire();
    });
  }
}

/** The actions as they stand, re-read when one is registered or taken away. */
export function useActions() {
  const registry = useService(IActionRegistry);
  return useEvent(registry.onDidChange, () => registry.actions);
}
