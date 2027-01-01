import type { ConfigProblem } from "~/shared/server/repo";

/** What is wrong in a settings file: the line, the key, and what to do about it. */
export function Problems({ of, className = "" }: { of: ConfigProblem[]; className?: string }) {
  return (
    <ul className="whitespace-normal">
      {of.map((p) => (
        <li key={`${p.key}:${p.line}:${p.message}`} className={`flex gap-2 text-caption ${className}`}>
          {p.line ? <span className="w-9 shrink-0 font-mono text-micro text-ink-3 tabular-nums">:{p.line}</span> : null}
          <span className="min-w-0 text-pretty wrap-anywhere text-ink-2">
            {p.key ? <span className="font-mono text-micro text-ink">{p.key} </span> : null}
            {p.message}
          </span>
        </li>
      ))}
    </ul>
  );
}
