import { type ReactNode, useEffect, useRef, useState } from "react";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { IconButton } from "~/ui/Button";
import { Copy } from "~/ui/icons";

/**
 * A code block in Markdown. A block that can't wrap (a diagram) and is wider than the text scrolls
 * sideways inside itself, and fades at the edge that hides more, so it reads as "there's more"
 * rather than as cut off.
 */
export function CodeFrame({
  children,
  lang,
  source,
}: {
  children: ReactNode;
  lang?: string | undefined;
  source?: string | undefined;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState({ before: false, after: false });
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => {
      const before = el.scrollLeft > 0;
      const after = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
      setMore((m) => (m.before === before && m.after === after ? m : { before, after }));
    };
    measure();
    // Highlighted code arrives late and the panel can be resized: watch the size, not just once.
    const watch = new ResizeObserver(measure);
    watch.observe(el);
    if (el.firstElementChild) watch.observe(el.firstElementChild);
    el.addEventListener("scroll", measure, { passive: true });
    return () => {
      watch.disconnect();
      el.removeEventListener("scroll", measure);
    };
  }, []);
  const frame = (
    <div
      ref={box}
      className="code-frame"
      data-more-before={more.before || undefined}
      data-more-after={more.after || undefined}
    >
      {children}
    </div>
  );
  return source === undefined ? frame : <CodeBlockHead lang={lang} source={source} frame={frame} />;
}

/** A named block's header: its language, and a button to copy it. */
function CodeBlockHead({ lang, source, frame }: { lang?: string | undefined; source: string; frame: ReactNode }) {
  const clipboard = useService(IClipboardService);
  return (
    <div className="code-block">
      <div className="flex h-7 items-center gap-2 pr-1 pl-3 shadow-hairline-b">
        <span className="min-w-0 flex-1 truncate font-mono text-micro text-ink-3">{lang ?? "text"}</span>
        <IconButton size="sm" label="Copy" onClick={() => clipboard.copy(source, "the code")}>
          <Copy />
        </IconButton>
      </div>
      {frame}
    </div>
  );
}

/** Which kind of line of a unified diff this is: added, removed, a hunk's header, or context. */
export function diffLineKind(line: string): "add" | "del" | "hunk" | "context" {
  if (line.startsWith("@@")) return "hunk";
  if (line.startsWith("+") && !line.startsWith("+++")) return "add";
  if (line.startsWith("-") && !line.startsWith("---")) return "del";
  return "context";
}

/** A ```diff block, coloured as nit colours a diff: added lines green, removed ones red. */
export function DiffLines({ source }: { source: string }) {
  return (
    <pre className="diff">
      <code>
        {source.split("\n").map((line, i) => {
          const kind = diffLineKind(line);
          // The first character is the line's mark (+, - or a space), drawn in its own gutter.
          const marked = kind === "add" || kind === "del" || (kind === "context" && line.startsWith(" "));
          return (
            // biome-ignore lint/suspicious/noArrayIndexKey: lines of one fixed block
            <span key={i} className="line" data-kind={kind}>
              <span className="sign">{marked ? line.charAt(0).trim() : ""}</span>
              <span className="text">{(marked ? line.slice(1) : line) || " "}</span>
            </span>
          );
        })}
      </code>
    </pre>
  );
}
