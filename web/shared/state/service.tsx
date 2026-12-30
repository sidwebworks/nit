import { useSelector } from "@tanstack/react-store";
import { Store as TanStackStore } from "@tanstack/store";
import { createContext, type ReactNode, use, useCallback, useSyncExternalStore } from "react";
import type { Event } from "../lib/event";
import { type IDisposable, toDisposable } from "../lib/lifecycle";

/**
 * How services find each other. A service is a class behind an interface; its identifier has the
 * interface's name, so `INotificationService` is both the type and what `useService` is given.
 * Services are made once, in order, by `web/app/services.ts`, and each is handed the ones it uses
 * in its constructor: nothing here decides an order or makes anything.
 */
export type ServiceIdentifier<T> = { readonly id: string; readonly _serviceType?: T };

export const createServiceId = <T,>(id: string): ServiceIdentifier<T> => ({ id });

/** What an action or a settings row is handed to reach the services it uses. */
export type ServiceAccessor = Pick<ServiceCollection, "get">;

/** The services of one page, by identifier. Disposing it disposes each, newest first. */
export class ServiceCollection implements IDisposable {
  private readonly servicesById = new Map<string, unknown>();

  set<T>(id: ServiceIdentifier<T>, service: T): T {
    this.servicesById.set(id.id, service);
    return service;
  }

  get<T>(id: ServiceIdentifier<T>): T {
    if (!this.servicesById.has(id.id)) throw new Error(`No ${id.id}: web/app/services.ts makes every service.`);
    return this.servicesById.get(id.id) as T;
  }

  dispose() {
    for (const service of [...this.servicesById.values()].reverse()) (service as Partial<IDisposable>).dispose?.();
    this.servicesById.clear();
  }
}

const ServicesContext = createContext<ServiceCollection | null>(null);

/** Gives the page's services to every component under it (a test can give fakes instead). */
export function ServicesProvider({ services, children }: { services: ServiceCollection; children: ReactNode }) {
  return <ServicesContext value={services}>{children}</ServicesContext>;
}

/** The service with this identifier. */
export function useService<T>(id: ServiceIdentifier<T>): T {
  const services = use(ServicesContext);
  if (!services) throw new Error("useService needs a ServicesProvider above it.");
  return services.get(id);
}

/** All of them, for what is handed an accessor (an action, a settings row). */
export function useServices(): ServiceAccessor {
  const services = use(ServicesContext);
  if (!services) throw new Error("useServices needs a ServicesProvider above it.");
  return services;
}

/**
 * Reads a service the same way everywhere: `read` again whenever `event` fires. `read` must
 * return the same value while nothing changed (a field, not a new object).
 */
export function useEvent<T>(event: Event<unknown>, read: () => T): T {
  const subscribe = useCallback(
    (onChange: () => void) => {
      const subscription = event(onChange);
      return () => subscription.dispose();
    },
    [event],
  );
  return useSyncExternalStore(subscribe, read);
}

export type StatePatch<T> = Partial<T> | ((state: T) => Partial<T>);

/**
 * One reactive object the page reads from. Each service owns a slice of it (its fields) and is
 * handed the store narrowed to that slice, so a component's `useStore(s => s.field)` keeps
 * working whichever service changes the field.
 */
export interface IStore<T> {
  get(): T;
  set(patch: StatePatch<T>): void;
  readonly onDidChange: Event<void>;
}

/** TanStack Store underneath, in the shape the services are handed: a patch merges into the state. */
export class Store<T extends object> implements IStore<T> {
  /** For React (`useSelector`) and anything else that reads TanStack stores. */
  readonly source: TanStackStore<T>;

  constructor(initialState: T) {
    this.source = new TanStackStore(initialState);
  }

  get() {
    return this.source.get();
  }

  set(patch: StatePatch<T>) {
    this.source.setState((state) => ({ ...state, ...(typeof patch === "function" ? patch(state) : patch) }));
  }

  readonly onDidChange: Event<void> = (listener) => {
    const subscription = this.source.subscribe(() => listener());
    return toDisposable(() => subscription.unsubscribe());
  };
}

/**
 * A component's read of the store: re-rendered only when what `select` returns changes. With
 * `compare` (TanStack's `shallow`, say), a selector may return a new object or list each time.
 */
export const useStoreSelector = <T extends object, U>(
  store: Store<T>,
  select: (state: T) => U,
  compare?: (a: U, b: U) => boolean,
) => useSelector(store.source, select, compare !== undefined ? { compare } : {});
