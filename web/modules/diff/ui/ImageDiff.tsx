import type { FileDiffMetadata } from "@pierre/diffs";
import { keepPreviousData, queryOptions, useQuery } from "@tanstack/react-query";
import { type CSSProperties, type ReactNode, useState } from "react";
import { counted } from "~/shared/lib/words";
import { reviewApi } from "~/shared/server/api";
import { FIXED, LIVE } from "~/shared/server/query";
import { Switch } from "~/ui/Field";
import { fileSize } from "~/ui/files";
import { Waiting } from "~/ui/marks";
import { TextSegmented } from "~/ui/Segmented";
import { hasPixelDiff } from "../file-facts";

type Dims = { width: number; height: number };
type Loaded = { src: string; bytes: number | null } | "missing" | null;

/** One side's picture: whether nit has it, and its size. Its address names its version, when it has one. */
const imageQuery = (src: string, isVersioned: boolean) =>
  queryOptions({
    queryKey: ["image", src],
    queryFn: async ({ signal }) => {
      const res = await fetch(src, { method: "HEAD", signal });
      const length = res.headers.get("content-length");
      return res.ok ? { src, bytes: length ? Number(length) : null } : ("missing" as const);
    },
    ...(isVersioned ? FIXED : LIVE),
  });

/**
 * One side's image, shown from the review's `image` itself (never a `blob:` URL, which would drop the
 * sandbox CSP an SVG opened in its own tab needs); a HEAD gives its size. `version` (the git
 * object id) busts the cache.
 */
function useImage(side: "old" | "new", path: string | null, version: string | undefined): Loaded {
  const src = `${reviewApi}/image?${new URLSearchParams({ side, path: path ?? "", v: version ?? "" })}`;
  const { data, isError } = useQuery({ ...imageQuery(src, !!version), enabled: path !== null });
  return data ?? (isError ? "missing" : null);
}

/** The caption's room over a picture: its line and the space under it. */
const CAPTION = 26;

/**
 * A picture as large as its place allows and no larger than it is. `beside` is the most either side
 * measures, so two of them are drawn to one scale and a picture that grew looks larger.
 */
const fit = (d: Dims, beside: Dims = d, above = 0): CSSProperties => ({
  aspectRatio: `${d.width} / ${d.height}`,
  width: `min(${d.width}px, 100cqw * ${d.width / beside.width}, (100cqh - ${above}px) * ${d.width / beside.height})`,
});

/** The pictures of a file, side by side or stacked, each hugged by its own ground. */
function Sides({
  layout,
  sides,
}: {
  layout: "split" | "unified";
  sides: { label: string; image: Loaded; tone: "red" | "green" }[];
}) {
  const [sizes, setSizes] = useState<Record<string, Dims>>({});
  const known = Object.values(sizes);
  const beside = {
    width: Math.max(1, ...known.map((d) => d.width)),
    height: Math.max(1, ...known.map((d) => d.height)),
  };
  // Drawn once every side has its size: a second one coming in would change the first's scale.
  const isReady = sides.every((s) => s.image === "missing" || (s.image && sizes[s.image.src]));
  return (
    <div className={`flex h-full gap-6 p-4 ${layout === "split" ? "flex-row" : "flex-col"}`}>
      {sides.map(({ label, image, tone }) => {
        const src = image && image !== "missing" ? image.src : null;
        const size = src ? sizes[src] : undefined;
        return (
          <div key={label} className="@container-[size] flex min-h-40 min-w-0 flex-1 justify-center">
            <figure
              className={isReady ? "" : "opacity-0"}
              style={size ? { width: fit(size, beside, CAPTION).width } : {}}
            >
              <figcaption className="flex h-[18px] items-center gap-2 text-caption whitespace-nowrap text-ink-3 tabular-nums">
                <span className={`font-medium ${tone === "red" ? "text-red-ink" : "text-green-ink"}`}>{label}</span>
                {size ? (
                  <span>
                    {size.width} × {size.height}
                  </span>
                ) : null}
                {image && image !== "missing" && image.bytes !== null ? <span>{fileSize(image.bytes)}</span> : null}
              </figcaption>
              {src ? (
                <img
                  src={src}
                  alt={label}
                  className="image-backdrop mt-2 block h-auto w-full rounded-chip"
                  onLoad={(e) => {
                    const { naturalWidth, naturalHeight } = e.currentTarget;
                    // An SVG with no size of its own reports none in some browsers.
                    const measured = { width: naturalWidth || 300, height: naturalHeight || 150 };
                    setSizes((s) => ({ ...s, [src]: measured }));
                  }}
                />
              ) : image === "missing" ? (
                <p className="mt-2 text-body text-ink-3">Couldn't load this picture</p>
              ) : null}
            </figure>
          </div>
        );
      })}
    </div>
  );
}

/** What the review's `image-diff` says about a changed picture. */
type Compared =
  | { old: Dims; new: Dims; identical: boolean; count: number; percentage: number }
  | { unreadable: "format" | "size" | "broken" };
/** How far apart two colours may be (0 to 1) and still count as the same. */
const DEFAULT_TOLERANCE = 0.1;

/** The last answer stays while the next is on its way: the figures don't blink as the tolerance changes. */
const comparedQuery = (query: string, isVersioned: boolean) =>
  queryOptions({
    queryKey: ["image-diff", query],
    queryFn: async ({ signal }) => {
      const res = await fetch(`${reviewApi}/image-diff?${query}`, { signal });
      if (!res.ok) throw new Error(`The pictures weren't compared: HTTP ${res.status}`);
      return res.json() as Promise<Compared>;
    },
    placeholderData: keepPreviousData,
    ...(isVersioned ? FIXED : LIVE),
  });

const dims = (d: Dims) => `${d.width}×${d.height}`;
const percent = (p: number) => `${p >= 10 ? p.toFixed(0) : p >= 0.1 ? p.toFixed(1) : p.toPrecision(1)}%`;
const FORMAT_NAMES: Record<string, string> = { svg: "an SVG", gif: "a GIF", webp: "a WebP", avif: "an AVIF" };

/** Why the pixels can't be compared, said plainly. */
function unreadable(why: "format" | "size" | "broken", name: string) {
  const ext = name.split(".").pop()?.toLowerCase() ?? "";
  if (why === "format")
    return `The pixel diff reads PNGs and JPEGs, and this is ${FORMAT_NAMES[ext] ?? `a .${ext} file`}`;
  if (why === "size") return "Too large for a pixel diff: it compares pictures up to 25 megapixels";
  return "One side doesn't decode, so its pixels can't be compared";
}

type Answer = Exclude<Compared, { unreadable: string }>;
const isSameSize = (a: Answer) => a.old.width === a.new.width && a.old.height === a.new.height;
const srcOf = (image: Loaded) => (image && image !== "missing" ? image.src : null);

/** What nit found between the two sides; `ready` once it could compare them. */
function useCompared(file: FileDiffMetadata, tolerance: number, antialiasing: boolean) {
  const query = new URLSearchParams({
    path: file.name,
    prev: file.prevName ?? file.name,
    threshold: String(tolerance),
    aa: antialiasing ? "1" : "0",
    v: `${file.prevObjectId ?? ""}:${file.newObjectId ?? ""}`,
  }).toString();
  const answer = useQuery(comparedQuery(query, !!file.prevObjectId && !!file.newObjectId));
  const compared = answer.isError ? "failed" : (answer.data ?? null);
  const ready = compared && compared !== "failed" && !("unreadable" in compared) ? compared : null;
  return { query, compared, ready } as const;
}

/**
 * The changed pixels of a picture with both sides: in red over the picture faded to grey, or the
 * two sides under a divider to drag. The tolerance and anti-aliasing change what counts.
 */
function PixelDiff({
  file,
  layout,
  before,
  after,
}: {
  file: FileDiffMetadata;
  layout: "split" | "unified";
  before: Loaded;
  after: Loaded;
}) {
  const [tolerance, setTolerance] = useState(DEFAULT_TOLERANCE);
  const [antialiasing, setAntialiasing] = useState(false);
  const [view, setView] = useState<View>("highlight");
  const [divider, setDivider] = useState(50);
  const { query, compared, ready } = useCompared(file, tolerance, antialiasing);
  // Identical pixels have nothing to tune or highlight: the picture is shown as it is.
  const isChanged = !!ready && !ready.identical;
  return (
    <div className="flex h-full flex-col gap-2 p-4">
      <div className="flex min-h-7 flex-wrap items-center gap-x-4 gap-y-2 text-caption tabular-nums" aria-live="polite">
        <Outcome compared={compared} name={file.name} />
        {isChanged ? (
          <Tuning>
            {isSameSize(ready) ? <HowToShow value={view} onChange={setView} /> : null}
            <Tolerance value={tolerance} onChange={setTolerance} />
            <span className="flex items-center gap-2">
              <Switch on={antialiasing} onChange={setAntialiasing} label="Ignore anti-aliasing" />
              <span aria-hidden>Ignore anti-aliasing</span>
            </span>
          </Tuning>
        ) : null}
      </div>
      {compared && !ready ? (
        <Uncompared layout={layout} before={before} after={after} />
      ) : (
        <div className="relative min-h-40 flex-1">
          <div className="absolute inset-0 flex justify-center @container-[size]">
            {ready ? (
              <Changed
                compared={ready}
                view={view}
                before={before}
                after={after}
                query={query}
                divider={divider}
                onMove={setDivider}
              />
            ) : null}
          </div>
        </div>
      )}
    </div>
  );
}

type View = "highlight" | "swipe";

const Tuning = ({ children }: { children: ReactNode }) => (
  <div className="ml-auto flex flex-wrap items-center gap-x-4 gap-y-2 text-ink-2">{children}</div>
);

/** The pixels can't be compared: the pictures themselves still can. */
const Uncompared = ({ layout, before, after }: { layout: "split" | "unified"; before: Loaded; after: Loaded }) => (
  <div className="-mx-4 min-h-0 flex-1">
    <Sides
      layout={layout}
      sides={[
        { label: "Before", image: before, tone: "red" },
        { label: "After", image: after, tone: "green" },
      ]}
    />
  </div>
);

/** The change itself: highlighted over the picture, or its two sides under a divider. */
function Changed({
  compared,
  view,
  before,
  after,
  query,
  divider,
  onMove,
}: {
  compared: Answer;
  view: View;
  before: Loaded;
  after: Loaded;
  query: string;
  divider: number;
  onMove: (at: number) => void;
}) {
  const isSame = isSameSize(compared);
  return (
    <Overlaid compared={compared} oldSrc={srcOf(before)} newSrc={srcOf(after)}>
      {(oldSrc, newSrc) => {
        // Pictures of two sizes don't line up: the old one, with what is known of the change over it.
        if (!isSame) return <Highlight src={oldSrc} isNew={false} query={query} />;
        if (view === "swipe") return <Swipe oldSrc={oldSrc} newSrc={newSrc} at={divider} onMove={onMove} />;
        return <Highlight src={newSrc} isNew query={query} />;
      }}
    </Overlaid>
  );
}

const HowToShow = ({ value, onChange }: { value: View; onChange: (view: View) => void }) => (
  <TextSegmented
    label="How to show the change"
    value={value}
    onChange={onChange}
    options={[
      { value: "highlight", label: "Highlight" },
      { value: "swipe", label: "Swipe" },
    ]}
  />
);

/** What the comparison found, in a line. */
function Outcome({ compared, name }: { compared: Compared | "failed" | null; name: string }) {
  if (!compared) return <Waiting>Comparing pixels</Waiting>;
  if (compared === "failed") return <span className="text-ink-3">Couldn't compare these pictures</span>;
  if ("unreadable" in compared) return <span className="text-ink-3">{unreadable(compared.unreadable, name)}</span>;
  if (compared.identical) return <span className="text-ink">Same pixels, only the file changed</span>;
  if (!isSameSize(compared))
    return (
      <span className="text-ink">
        Different sizes: {dims(compared.old)} → {dims(compared.new)}
        <span className="ml-2 text-ink-3">{percent(compared.percentage)} of pixels differ</span>
      </span>
    );
  if (compared.count === 0) return <span className="text-ink">No pixel changed beyond the tolerance</span>;
  return (
    <span className="text-ink">
      {percent(compared.percentage)} of pixels changed
      <span className="ml-2 text-ink-3">{counted(compared.count, "pixel")}</span>
    </span>
  );
}

function Tolerance({ value, onChange }: { value: number; onChange: (tolerance: number) => void }) {
  // The slider's place while it moves: each place would be a comparison, so only where it stops is.
  const [sliding, setSliding] = useState<number | null>(null);
  const shown = sliding ?? value;
  const commit = () => {
    if (sliding !== null) onChange(sliding);
    setSliding(null);
  };
  return (
    <label className="flex items-center gap-2">
      Tolerance
      <input
        type="range"
        min={0}
        max={0.5}
        step={0.01}
        value={shown}
        aria-valuetext={shown.toFixed(2)}
        onChange={(e) => setSliding(Number(e.currentTarget.value))}
        onPointerUp={commit}
        onKeyUp={commit}
        onBlur={commit}
        className="h-1 w-24 cursor-pointer [accent-color:var(--accent-solid)]"
      />
      <span className="w-7 text-ink-3">{shown.toFixed(2)}</span>
    </label>
  );
}

/** The two pictures laid on each other, at the size of the old one: what changed in them, or the new one alone when nothing did. */
function Overlaid({
  compared,
  oldSrc,
  newSrc,
  children,
}: {
  compared: Answer;
  oldSrc: string | null;
  newSrc: string | null;
  children: (oldSrc: string, newSrc: string) => ReactNode;
}) {
  if (!oldSrc || !newSrc) return null;
  return (
    <div className="image-backdrop relative self-start" style={fit(compared.old)}>
      {compared.identical ? (
        <img src={newSrc} alt="After" className="absolute inset-0 size-full" />
      ) : (
        children(oldSrc, newSrc)
      )}
    </div>
  );
}

/** The changed pixels in red over a picture: `src`, the new one, or the old where their sizes differ. */
function Highlight({ src, isNew, query }: { src: string; isNew: boolean; query: string }) {
  return (
    <>
      {/* The mask is drawn on the old picture's pixels: under it, the picture that size. */}
      <img src={src} alt={isNew ? "After" : "Before"} className="absolute inset-0 size-full opacity-35 grayscale" />
      <img
        src={`${reviewApi}/image-diff?${query}&mask=1`}
        alt="Changed pixels"
        className="absolute inset-0 size-full [filter:drop-shadow(0_0_1px_var(--red))] [image-rendering:pixelated]"
      />
    </>
  );
}

/** The old picture left of a divider and the new one right of it. */
function Swipe({
  oldSrc,
  newSrc,
  at: divider,
  onMove,
}: {
  oldSrc: string;
  newSrc: string;
  at: number;
  onMove: (at: number) => void;
}) {
  return (
    <>
      <input
        type="range"
        min={0}
        max={100}
        value={divider}
        aria-label="Divider between before and after"
        aria-valuetext={`${divider}% before`}
        onChange={(e) => onMove(Number(e.currentTarget.value))}
        className="peer absolute inset-0 z-10 size-full cursor-ew-resize appearance-none bg-transparent opacity-0"
      />
      <img src={oldSrc} alt="Before" className="absolute inset-0 size-full" />
      <img
        src={newSrc}
        alt="After"
        className="absolute inset-0 size-full"
        style={{ clipPath: `inset(0 0 0 ${divider}%)` }}
      />
      <span
        aria-hidden
        className="pointer-events-none absolute inset-y-0 w-px bg-accent-solid shadow-[0_0_0_1px_var(--page)] peer-focus-visible:w-0.5 peer-focus-visible:bg-accent"
        style={{ left: `${divider}%` }}
      />
      <span className="pointer-events-none absolute top-2 left-2 rounded-chip bg-surface px-1.5 text-caption font-medium text-red shadow-raised">
        Before
      </span>
      <span className="pointer-events-none absolute top-2 right-2 rounded-chip bg-surface px-1.5 text-caption font-medium text-green shadow-raised">
        After
      </span>
    </>
  );
}

/**
 * A changed image: before and after, side by side in split layout or stacked in unified, or its
 * pixel diff when `diff` is on and it has both sides.
 */
export function ImageDiff({
  file,
  layout,
  diff,
}: {
  file: FileDiffMetadata;
  layout: "split" | "unified";
  diff: boolean;
}) {
  const hasOld = file.type !== "new";
  const hasNew = file.type !== "deleted";
  const before = useImage("old", hasOld ? (file.prevName ?? file.name) : null, file.prevObjectId);
  const after = useImage("new", hasNew ? file.name : null, file.newObjectId);
  if (diff && hasPixelDiff(file))
    return <PixelDiff key={file.name} file={file} layout={layout} before={before} after={after} />;
  return (
    <Sides
      key={file.name}
      layout={layout}
      sides={[
        ...(hasOld ? [{ label: hasNew ? "Before" : "Deleted", image: before, tone: "red" as const }] : []),
        ...(hasNew ? [{ label: hasOld ? "After" : "Added", image: after, tone: "green" as const }] : []),
      ]}
    />
  );
}
