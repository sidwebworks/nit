import { createStore, del, entries, set } from "idb-keyval";
import { settledWithin } from "./async";

// The page's only door to browser storage (biome.json bans `localStorage` and `sessionStorage`
// elsewhere). What lasts between visits is in IndexedDB, which every tab shares; what is one
// tab's alone is in `sessionStorage`. Neither ever throws.

/**
 * Values kept in this browser for the next visit, shared by every tab. All of them are read once,
 * before the page draws (`loadBrowserKept`), so a read is at once and draws nothing late; a change
 * is kept in memory, then written. Where it can't be written it lasts for this visit, and over this
 * tab's reloads.
 */
export type Kept = {
  read(key: string): string | null;
  /** Keeps `value` at `key`; null removes it. */
  keep(key: string, value: string | null): void;
  keys(): string[];
  /** Stops listening for changes from other tabs, where the kept values came from a channel. */
  dispose?(): void;
};

/** Where kept values are written: IndexedDB in the browser, a map in a test. */
export type KeptBackend = {
  entries(): Promise<[IDBValidKey, unknown][]>;
  set(key: string, value: string): Promise<void>;
  del(key: string): Promise<void>;
};

/** A change one tab made, told to the others so what they hold in memory stays the same. */
type Change = { key: string; value: string | null };
export type Tabs = Pick<BroadcastChannel, "postMessage" | "addEventListener"> &
  Partial<Pick<BroadcastChannel, "removeEventListener">>;

function parseChange(data: unknown): Change | null {
  if (typeof data !== "object" || data === null) return null;
  const { key, value } = data as { key?: unknown; value?: unknown };
  if (typeof key !== "string") return null;
  if (typeof value !== "string" && value !== null) return null;
  return { key, value };
}

/** How long the page waits for what is kept before it goes on without it. */
const LOAD_WAIT_MS = 1000;

/**
 * A change IndexedDB hasn't said it wrote, in this tab's own storage under this prefix. A write
 * comes back later, and a page that unloads meanwhile (a reload, a link, a change kept as it is
 * left) can lose it: the next page reads it from here, and writes it again. index.html reads it too.
 */
const UNSAVED = "nit.unsaved:";

/** This tab's own storage, as far as the changes waiting in it are concerned. */
export type Session = () => Pick<Storage, "getItem" | "setItem" | "removeItem" | "key" | "length">;

/** The changes a page of this tab made that IndexedDB may not have. */
function unsavedIn(session: Session): Change[] {
  const changes: Change[] = [];
  const parsed = (text: string | null): unknown => {
    try {
      return JSON.parse(text ?? "");
    } catch {
      return undefined; // something else wrote there
    }
  };
  try {
    const storage = session();
    for (let i = 0; i < storage.length; i++) {
      const name = storage.key(i);
      if (!name?.startsWith(UNSAVED)) continue;
      const value = parsed(storage.getItem(name));
      if (typeof value === "string" || value === null) changes.push({ key: name.slice(UNSAVED.length), value });
    }
  } catch {
    // blocked: nothing waits
  }
  return changes;
}

/** Values that last only while the page is open: where nothing can be stored, and in a test. */
export function keptInMemory(): Kept {
  const values = new Map<string, string>();
  return {
    read: (key) => values.get(key) ?? null,
    keep: (key, value) => void (value === null ? values.delete(key) : values.set(key, value)),
    keys: () => [...values.keys()],
  };
}

/**
 * Reads everything `backend` holds into memory, waiting at most `waitMs`: storage that is slower
 * or fails leaves the page with nothing kept rather than not loading. A change this tab made that
 * `backend` may not have (`UNSAVED`, in `session`) goes over it, and is written again. `tabs` hears
 * and tells the changes other tabs make. A write that fails is logged once.
 */
export async function loadKept({
  backend,
  tabs = null,
  session = tabStorage,
  waitMs = LOAD_WAIT_MS,
  log = console.warn,
}: {
  backend: KeptBackend;
  tabs?: Tabs | null;
  session?: Session;
  waitMs?: number;
  log?: (message: string, error: unknown) => void;
}): Promise<Kept> {
  const memory = keptInMemory();
  let isLoading = true;
  const loading = backend.entries().then(
    (all) => {
      if (!isLoading) return;
      for (const [key, value] of all) if (typeof key === "string" && typeof value === "string") memory.keep(key, value);
    },
    (error: unknown) => log("nit couldn't read what this browser keeps, so it starts from nothing.", error),
  );
  await settledWithin([loading], waitMs);
  isLoading = false;

  let hasFailed = false;
  const failed = (error: unknown) => {
    if (hasFailed) return;
    hasFailed = true;
    log("nit couldn't write to this browser's storage, so what it keeps lasts for this visit.", error);
  };
  // Waits in `session` until `backend` has it: the same change made again since waits on.
  const write = ({ key, value }: Change) => {
    const waiting = JSON.stringify(value);
    keepInSession(UNSAVED + key, waiting, session);
    const written = () => {
      if (readSession(UNSAVED + key, session) === waiting) keepInSession(UNSAVED + key, null, session);
    };
    void (value === null ? backend.del(key) : backend.set(key, value)).then(written, failed);
  };
  for (const change of unsavedIn(session)) {
    memory.keep(change.key, change.value);
    write(change);
  }
  const onTabMessage = ({ data }: MessageEvent<unknown>) => {
    const change = parseChange(data);
    if (change) memory.keep(change.key, change.value);
  };
  tabs?.addEventListener("message", onTabMessage);
  return {
    read: memory.read,
    keys: memory.keys,
    keep(key, value) {
      memory.keep(key, value);
      tabs?.postMessage({ key, value } satisfies Change);
      write({ key, value });
    },
    dispose() {
      tabs?.removeEventListener?.("message", onTabMessage);
    },
  };
}

// index.html reads the same database, before any of the page's scripts.
const DATABASE = "nit-kept";
const STORE = "kept";

function indexedDbBackend(): KeptBackend {
  const store = createStore(DATABASE, STORE);
  // Where IndexedDB is turned off, opening it throws: inside `then`, that fails the one read or write.
  const opened = <T>(use: () => Promise<T>) => Promise.resolve().then(use);
  return {
    entries: () => opened(() => entries(store)),
    set: (key, value) => opened(() => set(key, value, store)),
    del: (key) => opened(() => del(key, store)),
  };
}

/**
 * What this browser keeps, read into memory. Once a page: through `keptQuery`
 * (`shared/server/query.ts`), which the root route loads before any page draws.
 */
export async function loadBrowserKept(): Promise<Kept> {
  if (typeof indexedDB === "undefined") return keptInMemory();
  const channel = new BroadcastChannel(DATABASE);
  const kept = await loadKept({ backend: indexedDbBackend(), tabs: channel });
  return {
    ...kept,
    dispose() {
      kept.dispose?.();
      channel.close();
    },
  };
}

/** This tab's own storage: it lasts over a reload, and no other tab reads it. */
export function tabStorage() {
  return sessionStorage;
}

/** The value this tab kept at `key`, or null when there is none or storage is blocked. */
export function readSession(key: string, session: () => Pick<Storage, "getItem"> = tabStorage): string | null {
  try {
    return session().getItem(key);
  } catch {
    return null;
  }
}

/** Keeps `value` at `key` for this tab (null removes it); false when storage that is full or blocked kept nothing. */
export function keepInSession(
  key: string,
  value: string | null,
  session: () => Pick<Storage, "setItem" | "removeItem"> = tabStorage,
): boolean {
  try {
    if (value === null) session().removeItem(key);
    else session().setItem(key, value);
    return true;
  } catch {
    return false;
  }
}
