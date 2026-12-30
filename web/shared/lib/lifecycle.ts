/** Does nothing: for a failure that is no news, or a call nobody waits for. */
export const noop = () => {};

/**
 * Lifetimes. Anything that must stop (a listener, a timer, a subscription, a pacer) is a
 * disposable, and is registered with the object that owns it, so it ends when its owner does.
 */
export interface IDisposable {
  dispose(): void;
}

export const toDisposable = (dispose: () => void): IDisposable => ({ dispose });

/** Everything one owner must stop. Disposing it disposes each, once, newest first. */
export class DisposableStore implements IDisposable {
  private readonly items = new Set<IDisposable>();
  private disposed = false;

  get isDisposed() {
    return this.disposed;
  }

  /** Registers `item` and returns it. Added after disposal, it is disposed at once. */
  add<T extends IDisposable>(item: T): T {
    if (this.disposed) {
      if (import.meta.env?.DEV) console.warn("A disposable was added to a store that is already disposed.");
      item.dispose();
    } else this.items.add(item);
    return item;
  }

  /** Disposes what it holds and stays usable. */
  clear() {
    const items = [...this.items].reverse();
    this.items.clear();
    for (const item of items) item.dispose();
  }

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.clear();
  }
}

/** At most one of a thing at a time: setting the next disposes the last. */
export class MutableDisposable<T extends IDisposable> implements IDisposable {
  private current: T | undefined;
  private disposed = false;

  get value(): T | undefined {
    return this.current;
  }

  set value(next: T | undefined) {
    if (next === this.current) return;
    this.current?.dispose();
    this.current = undefined;
    if (this.disposed) next?.dispose();
    else this.current = next;
  }

  clear() {
    this.value = undefined;
  }

  dispose() {
    this.disposed = true;
    this.current?.dispose();
    this.current = undefined;
  }
}

/** A base for anything with a lifetime: `register` what must end with it. */
export abstract class Disposable implements IDisposable {
  protected readonly store = new DisposableStore();

  protected register<T extends IDisposable>(item: T): T {
    return this.store.add(item);
  }

  dispose() {
    this.store.dispose();
  }
}
