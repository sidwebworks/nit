/** A number as nit writes every count: "20,000". */
export const count = (n: number) => n.toLocaleString("en");

/** A count and what it counts: "1 file", "20,000 files". */
export const counted = (n: number, one: string, many = `${one}s`) => `${count(n)} ${n === 1 ? one : many}`;

/** A count where there is room for four characters: "999", "1.2k", "20k". */
export const shortCount = (n: number) => (n < 1000 ? String(n) : `${Number((n / 1000).toFixed(n < 9950 ? 1 : 0))}k`);

export const basename = (p: string) => p.slice(p.lastIndexOf("/") + 1);
/** The folder with its slash, for a name drawn right after it: "src/" for "src/a.ts". */
export const dirname = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/") + 1) : "");
/** The folder alone: "src" for "src/a.ts", "" at the top. */
export const folderOf = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/")) : "");

/** "a.ts", "a.ts:4" or "a.ts:4-9" as a path and the line it starts at. */
export function placeIn(text: string): { path: string; line: number | null } {
  const at = /^(.*?):(\d+)(?:[-–]\d+)?$/.exec(text);
  if (!at) return { path: text, line: null };
  const [, path = "", line = "0"] = at;
  return { path, line: Number(line) };
}

/** `by` steps round a list of `length` from `at`: from -1 (nothing picked), forward is the first and back the last. */
export function roundFrom(length: number, at: number, by: number): number {
  if (length === 0) return -1;
  if (at < 0) return by > 0 ? 0 : length - 1;
  return (((at + by) % length) + length) % length;
}

/** A commit as it is named on screen: its first seven characters. */
export const shortSha = (sha: string) => sha.slice(0, 7);
