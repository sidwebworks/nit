import { type IDisposable, noop, toDisposable } from "./lifecycle";

/**
 * Events. An `Event<T>` is a function that takes a listener and returns the disposable that
 * removes it; an `Emitter<T>` is what fires one. An owner keeps the emitter private and exposes
 * `emitter.event` as `onDid…`.
 */
export type Event<T> = (listener: (value: T) => void) => IDisposable;

export class Emitter<T> implements IDisposable {
  private readonly listeners = new Set<(value: T) => void>();

  /** Subscribe; the result unsubscribes. */
  readonly event: Event<T> = (listener) => {
    this.listeners.add(listener);
    return toDisposable(() => this.listeners.delete(listener));
  };

  get hasListeners() {
    return this.listeners.size > 0;
  }

  /** Tells every listener there is now, in the order they subscribed. */
  fire(value: T) {
    for (const listener of [...this.listeners]) if (this.listeners.has(listener)) listener(value);
  }

  dispose() {
    this.listeners.clear();
  }
}

/**
 * Listens on a DOM target until disposed: the one way a listener is attached outside React
 * props, so it has an owner and can be removed.
 */
export function onDom<K extends keyof WindowEventMap>(
  target: Window,
  type: K,
  handler: (event: WindowEventMap[K]) => void,
  options?: AddEventListenerOptions | boolean,
): IDisposable;
export function onDom<K extends keyof DocumentEventMap>(
  target: Document,
  type: K,
  handler: (event: DocumentEventMap[K]) => void,
  options?: AddEventListenerOptions | boolean,
): IDisposable;
export function onDom<K extends keyof HTMLElementEventMap>(
  target: HTMLElement,
  type: K,
  handler: (event: HTMLElementEventMap[K]) => void,
  options?: AddEventListenerOptions | boolean,
): IDisposable;
export function onDom(
  target: EventTarget,
  type: string,
  handler: (event: globalThis.Event) => void,
  options?: AddEventListenerOptions | boolean,
): IDisposable;
export function onDom(
  target: EventTarget,
  type: string,
  handler: (event: never) => void,
  options?: AddEventListenerOptions | boolean,
): IDisposable {
  target.addEventListener(type, handler as EventListener, options);
  return toDisposable(() => target.removeEventListener(type, handler as EventListener, options));
}

/**
 * Runs `run` once someone sees the page: at once, or, in a page the browser drew ahead of a click
 * (index.html), when that click comes. For what tells nit, or you, that the page is open.
 */
export function onceShown(run: () => void): IDisposable {
  if (typeof document !== "undefined" && document.prerendering)
    return onDom(document, "prerenderingchange", run, { once: true });
  run();
  return toDisposable(noop);
}

/** Whether to keep things still: you asked for it in Settings, or your system does. main.tsx keeps the page's mark on both. */
export const isMotionReduced = () => document.documentElement.dataset["motion"] === "less";
