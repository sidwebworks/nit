import type { RecentReview } from "~/shared/server/nit";

/**
 * Whose choices Settings shows: everywhere's, or those of a `[repo."…".ai]` key, which is a
 * repository (`github.com/acme/shop`), an organization (`github.com/acme`) or a folder (`~/work`).
 */
export type Scope = {
  /** As config.toml has it; a review's id where a setting is asked for by review. */
  key: string;
  kind: "everywhere" | "organization" | "repository" | "folder";
  /** As it is read: github.com goes unsaid. */
  name: string;
  /** It has choices of its own. */
  isSaved: boolean;
};

export const EVERYWHERE: Scope = { key: "", kind: "everywhere", name: "Everywhere", isSaved: false };

/** Your home folder's path, as `~`. */
const tilde = (path: string) => path.replace(/^\/(Users|home)\/[^/]+(?=\/|$)/, "~");

function scopeOf(key: string, isSaved = false): Scope {
  if (/^[/~]/.test(key)) return { key, kind: "folder", name: tilde(key), isSaved };
  const kind = key.split("/").length > 2 ? "repository" : "organization";
  return { key, kind, name: key.replace(/^github\.com\//i, ""), isSaved };
}

/** A repository nit reviewed, by the id of a review of it. */
export const reviewedScope = (review: string, name: string): Scope => ({
  ...scopeOf(name),
  key: review,
  kind: "repository",
});

/** A review's repository, `github.com/Acme/shop`; its clone's folder when it is on no host. */
const repoOf = (r: RecentReview) => r.web?.replace(/^https?:\/\//, "") ?? r.clone;
const idOf = (scope: Scope) => scope.name.toLowerCase();

/** The latest review of the repository `key` names, to ask what it runs on. */
export const reviewOf = (key: string, reviews: RecentReview[]) =>
  reviews.find((r) => repoOf(r)?.toLowerCase() === tilde(key).toLowerCase())?.id ?? null;

/** `~/code/acme/shop`, then the folders it is in, up to your home's own. */
function foldersOf(clone: string): string[] {
  const parts = clone.split("/");
  return parts.slice(1).map((_, i) => parts.slice(0, parts.length - i).join("/"));
}

/** The saved scopes, then what your reviews could be given: organizations, repositories and folders. */
export function scopesOf(saved: string[], reviews: RecentReview[]): Scope[] {
  const repos = reviews.flatMap((r) => repoOf(r) ?? []);
  const hosted = repos.filter((key) => !/^[/~]/.test(key));
  const folders = reviews.flatMap((r) => (r.clone ? foldersOf(r.clone) : []));
  const found = [
    ...saved.map((key) => scopeOf(key, true)),
    ...hosted.map((key) => scopeOf(key.slice(0, key.lastIndexOf("/")))),
    ...hosted.map((key) => scopeOf(key)),
    ...folders.map((key) => scopeOf(key)),
  ];
  const byId = new Map<string, Scope>();
  for (const scope of found) {
    const known = byId.get(idOf(scope));
    // Keys are saved in lower case; a host says how the name is written.
    if (!known) byId.set(idOf(scope), scope);
    else if (known.isSaved && scope.kind !== "folder") byId.set(idOf(scope), { ...known, name: scope.name });
  }
  // A repository's key is compared in lower case, and nit's own are.
  return [...byId.values()].map((s) => (s.isSaved || s.kind === "folder" ? s : { ...s, key: s.key.toLowerCase() }));
}

/** What `typed` names by itself: a folder, `owner/name`, or an owner; null while it names nothing. */
export function typedScope(typed: string): Scope | null {
  const text = typed.trim().replace(/(?<=.)\/+$/, "");
  if (/^(~\/|\/)./.test(text)) return scopeOf(text);
  const key = text.replace(/^https?:\/\//, "").toLowerCase();
  if (!/^[\w.-]+(\/[\w.-]+)*$/.test(key)) return null;
  const hasHost = /^[^/]+\.[^/]+\//.test(key);
  return hasHost || key.split("/").length > 2 ? scopeOf(key) : scopeOf(`github.com/${key}`);
}

/** The scopes `typed` finds, by any part of their name, and last the one it names by itself. */
export function findScopes(scopes: Scope[], typed: string): Scope[] {
  const query = tilde(typed.trim()).toLowerCase();
  if (!query) return scopes;
  const found = scopes.filter((s) => idOf(s).includes(query));
  const own = typedScope(typed);
  if (!own || scopes.some((s) => idOf(s) === idOf(own))) return found;
  // A lone word is a search first: it is an owner's name only when it finds nothing.
  return query.includes("/") || !found.length ? [...found, own] : found;
}

/** The saved scope that `key` follows or goes over: its deepest folder, else its organization. */
export function widerScope(key: string, scopes: Scope[], reviews: RecentReview[]): Scope | null {
  const scope = scopeOf(key);
  const review = reviews.find((r) => r.id === reviewOf(key, reviews));
  const at = scope.kind === "folder" ? scope.name : review?.clone;
  const saved = scopes.filter((s) => s.isSaved && idOf(s) !== idOf(scope));
  const folders = saved
    .filter((s) => s.kind === "folder" && at?.startsWith(`${s.name}/`))
    .sort((a, b) => b.name.length - a.name.length);
  const organization = scope.kind === "repository" ? key.slice(0, key.lastIndexOf("/")).toLowerCase() : null;
  return folders[0] ?? saved.find((s) => s.key.toLowerCase() === organization) ?? null;
}
