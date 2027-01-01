import { Popover } from "@base-ui/react/popover";
import { createContext, type ReactNode, use } from "react";
import { pageReview } from "~/shared/server/api";
import { IClipboardService } from "~/shared/services/notification-service";
import { useService } from "~/shared/state/service";
import { IconButton } from "~/ui/Button";
import { InfoCircle, Undo, WarningTriangle } from "~/ui/icons";
import { POPUP } from "~/ui/Menu";
import { Skeleton } from "~/ui/marks";
import { Select } from "~/ui/Select";
import { Kbd } from "~/ui/Tooltip";

/**
 * What Settings is built from: the page, section, card and row it is laid out in, and the controls
 * a row holds. A page is one column under its title, and its rows sit in cards, a hairline between
 * them. Names are 13px/500, with a 12px line under each saying what the setting does; controls and
 * radii are the page's own scale.
 */

/** What's typed in the search, lower-cased; and where a row sits, which a search matches too. */
export const Find = createContext("");

const Where = createContext("");

/** One page of Settings. While searching, every page is drawn and the ones with no match are hidden. */
export function Page({
  title,
  about,
  mark,
  action,
  children,
}: {
  title: string;
  /** One line under the title: what the page's settings are for. */
  about?: string;
  /** Drawn before the title: nit's logo, on the page that is about nit itself. */
  mark?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div data-page className="mx-auto max-w-216 px-6 pt-10 pb-4 [&:not(:has([data-row]))]:hidden">
      {/* An action too wide to sit beside the words goes under them, so they keep their width. */}
      <header className="flex flex-wrap items-center gap-x-4 gap-y-3">
        <div className="min-w-64 flex-1">
          <div className="flex items-center gap-2.5">
            {mark}
            <h2 className="text-display font-semibold text-ink">{title}</h2>
          </div>
          {about ? <p className="mt-1 text-body text-pretty text-ink-3">{about}</p> : null}
        </div>
        {action}
      </header>
      <Where value={title}>{children}</Where>
    </div>
  );
}

/**
 * Cards under one heading. The heading is a label, the size of a row's name and a weight heavier,
 * so the page's title is the only large type on the page; its line goes under it, so it doesn't
 * read as one more row. A hairline across the column starts every section but a page's first.
 * Hidden when a search leaves it no row.
 */
export function Section({
  title,
  about,
  action,
  children,
}: {
  title?: string;
  about?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
}) {
  const where = use(Where);
  return (
    <section className="mt-6 not-first-of-type:mt-5 not-first-of-type:border-t not-first-of-type:border-line-soft not-first-of-type:pt-5 [&:not(:has([data-row]))]:hidden">
      {title || about ? (
        <header className="flex min-h-9 items-center gap-3 pb-2">
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            {title ? <h3 className="text-body font-semibold text-ink">{title}</h3> : null}
            {about ? <p className="text-caption text-pretty text-ink-3">{about}</p> : null}
          </div>
          {action}
        </header>
      ) : null}
      <Where value={`${where} ${title ?? ""}`}>{children}</Where>
    </section>
  );
}

/** Rows that belong together, on a surface of their own with a hairline between them. */
export function Card({ children }: { children: ReactNode }) {
  return (
    <div className="divide-y divide-line-soft rounded-card bg-surface px-4 inset-ring inset-ring-line-soft [&:not(:has([data-row]))]:hidden">
      {children}
    </div>
  );
}

const MARKS = {
  info: { says: "About", look: "text-ink-3 data-popup-open:text-ink hover:text-ink" },
  caution: { says: "Before you turn on", look: "text-orange" },
  problem: { says: "Problem with", look: "text-red" },
};

/** What a row keeps behind a mark by its name: an example of what it changes, or what is wrong with it. */
export function About({
  label,
  doc,
  example,
  mark = "info",
}: {
  label: string;
  doc?: string | undefined;
  example?: ReactNode;
  /** `caution`: something to know first, in orange. `problem`: something wrong, in red. */
  mark?: keyof typeof MARKS;
}) {
  return (
    <Popover.Root>
      <Popover.Trigger
        openOnHover
        delay={150}
        closeDelay={80}
        aria-label={`${MARKS[mark].says} ${label}`}
        className={`flex size-5 shrink-0 items-center justify-center rounded-chip ${MARKS[mark].look}`}
      >
        {mark === "info" ? <InfoCircle width={14} height={14} /> : <WarningTriangle width={14} height={14} />}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner side="bottom" align="start" sideOffset={6} collisionPadding={12} className="z-[60]">
          <Popover.Popup
            className={`${POPUP} ${example ? "w-[min(400px,calc(100vw-24px))] p-2" : "max-w-[280px] px-2.5 py-2"}`}
          >
            {doc ? <p className={`text-caption text-ink-2 ${example ? "px-1 pt-0.5 pb-2" : ""}`}>{doc}</p> : null}
            {example}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

type RowProps = {
  label: string;
  doc?: string | undefined;
  /** What is too long for the line under the name: said in a popover by it. */
  more?: string | undefined;
  example?: ReactNode;
  /** The action the row is about, by id: its key, yours if you bound another, shows by the name. */
  action?: string | undefined;
  /** A fact about the thing named, small and after the name: a version. */
  meta?: string | undefined;
  /** The setting's key in config.toml: shown on hover or focus, copied on click. */
  configKey?: string | undefined;
  /** What config.toml has wrong for this setting: a red mark by the name, the words in its popover. */
  error?: string | undefined;
  /**
   * What stays wrong until it is dealt with (a command you typed that nit won't take, an update that
   * failed): in red where the line under the name is, with Try again. A click that failed is a toast.
   */
  failed?: { said: string; retry: () => void } | undefined;
  find?: string | undefined;
  hint?: ReactNode;
  /** The control is a field that takes the room there is. */
  wide?: boolean | undefined;
  changed?: boolean | undefined;
  /** While a promise it gives is under way, the button shows it. */
  onReset?: (() => unknown) | undefined;
  /** Its control; none on a row that only says something. */
  children?: ReactNode;
};

/** The name, a dot when the value was changed, and what is there to know about it. */
function RowName({
  label,
  more,
  example,
  action,
  meta,
  configKey,
  error,
  changed,
}: Pick<RowProps, "label" | "more" | "example" | "action" | "meta" | "configKey" | "error" | "changed">) {
  const clipboard = useService(IClipboardService);
  return (
    <div className="flex min-w-0 items-center gap-1.5">
      <span className="shrink-0 text-body font-medium text-ink">{label}</span>
      {changed ? (
        <span className="size-1.5 shrink-0 rounded-full bg-accent">
          <span className="sr-only">Changed from the default</span>
        </span>
      ) : null}
      <Kbd action={action} />
      {meta ? <span className="shrink-0 font-mono text-micro text-ink-3 tabular-nums">{meta}</span> : null}
      {error ? <About label={label} doc={error} mark="problem" /> : null}
      {example || more ? <About label={label} doc={more} example={example} /> : null}
      {configKey ? (
        <button
          type="button"
          title="Copy the config key"
          aria-label={`Copy the config key ${configKey}`}
          onClick={() => clipboard.copy(configKey, "the config key")}
          className="min-w-0 truncate font-mono text-micro text-ink-3 opacity-0 group-focus-within/row:opacity-100 group-hover/row:opacity-100"
        >
          {configKey}
        </button>
      ) : null}
    </div>
  );
}

const Failed = ({ said, retry }: NonNullable<RowProps["failed"]>) => (
  <p role="alert" className="text-caption text-pretty text-red-ink">
    {said}{" "}
    <button
      type="button"
      onClick={retry}
      className="text-ink underline decoration-line-strong underline-offset-3 hover:decoration-ink"
    >
      Try again
    </button>
  </p>
);

/**
 * One setting: its name at the left with a line under it saying what it does, its control at the
 * right. A value changed from its default has a dot by its name and a reset that shows on hover or
 * focus. `hint` is a line of its own, kept for what the person has to do next. The row leaves the
 * page when a search misses it.
 */
export function Row({
  label,
  doc,
  more,
  example,
  action,
  meta,
  configKey,
  error,
  failed,
  find = "",
  hint,
  wide = false,
  changed = false,
  onReset,
  children,
}: RowProps) {
  const query = use(Find);
  const where = use(Where);
  if (query && !`${where} ${label} ${doc ?? ""} ${more ?? ""} ${find} ${configKey ?? ""}`.toLowerCase().includes(query))
    return null;
  return (
    <div
      data-row
      className={`group/row flex min-h-12 items-center gap-4 py-2.5 ${
        // In a phone's width a field goes under its name, at the row's full width.
        wide ? "@max-[520px]/settings:flex-col @max-[520px]/settings:items-stretch @max-[520px]/settings:gap-2" : ""
      }`}
    >
      <div className="flex min-w-0 flex-1 flex-col">
        <RowName {...{ label, more, example, action, meta, configKey, error, changed }} />
        {failed ? <Failed {...failed} /> : doc ? <p className="text-caption text-pretty text-ink-2">{doc}</p> : null}
        {hint ? <div className="truncate text-caption text-ink-2">{hint}</div> : null}
      </div>
      {changed && onReset ? (
        <span className="-mr-1 shrink-0 opacity-0 group-focus-within/row:opacity-100 group-hover/row:opacity-100">
          <IconButton label="Reset to default" side="top" onClick={onReset}>
            <Undo width={14} height={14} />
          </IconButton>
        </span>
      ) : null}
      {/* Every field is one width, so the fields of a card line up whatever their rows are called. */}
      <div
        className={
          wide
            ? "w-70 max-w-[55%] shrink-0 @max-[520px]/settings:w-full @max-[520px]/settings:max-w-none"
            : "flex shrink-0 items-center gap-1"
        }
      >
        {children}
      </div>
    </div>
  );
}

/**
 * One choice of a list, as a row of a card: a click anywhere on it but its own buttons picks it.
 * Native radios underneath, so the arrow keys move between them.
 */
export function ChoiceRow({
  group,
  label,
  kind,
  find = "",
  hint,
  isChosen,
  onChoose,
  children,
}: {
  /** The list it is one of. */
  group: string;
  label: string;
  /** What it is, after its name, when the name doesn't say. */
  kind?: string | undefined;
  find?: string | undefined;
  /** What is wrong with it, and what to do about it. */
  hint?: ReactNode;
  isChosen: boolean;
  onChoose: () => void;
  /** Its state and its buttons. */
  children?: ReactNode;
}) {
  const query = use(Find);
  const where = use(Where);
  if (query && !`${where} ${label} ${kind ?? ""} ${find}`.toLowerCase().includes(query)) return null;
  return (
    <div data-row className="group/row flex min-h-11 items-center gap-3">
      <label className="group flex min-w-0 flex-1 cursor-pointer items-center gap-3 self-stretch rounded-chip py-2 has-focus-visible:shadow-focus-field">
        <input
          type="radio"
          name={group}
          aria-label={label}
          checked={isChosen}
          onChange={onChoose}
          className="sr-only"
        />
        <span className="flex size-4 shrink-0 items-center justify-center rounded-full ring ring-line-strong group-has-checked:bg-accent-solid group-has-checked:ring-accent-solid">
          <span className="size-1.5 rounded-full bg-on-accent opacity-0 group-has-checked:opacity-100" />
        </span>
        <span className="flex min-w-0 flex-col">
          <span className="truncate text-body font-medium text-ink">
            {label}
            {kind ? <span className="ml-2 font-normal text-ink-3">{kind}</span> : null}
          </span>
          {hint ? <span className="text-caption text-pretty text-orange-ink">{hint}</span> : null}
        </span>
      </label>
      <div className="flex shrink-0 items-center gap-1">{children}</div>
    </div>
  );
}

/**
 * A preview that sits at the foot of a card, under the rows that change it, between the same two
 * edges as their names and controls. Not drawn while searching.
 */
export function Example({ children }: { children: ReactNode }) {
  return use(Find) ? null : <div className="py-4">{children}</div>;
}

/** Rows whose answer isn't in yet, drawn at the size they will have. */
export function Pending({ labels }: { labels: string[] }) {
  return (
    <Card>
      {labels.map((l) => (
        <Row key={l} label={l}>
          <output aria-label="Loading">
            <Skeleton className="w-28" />
          </output>
        </Row>
      ))}
    </Card>
  );
}

export const Cmd = ({ children }: { children: string }) => (
  <code className="rounded-chip bg-inset px-1 py-px font-mono text-caption text-ink ring ring-line">{children}</code>
);

/**
 * The repository Settings shows what's its own for (its language servers, its commands, what
 * co-review learned there), as a review of it by id. In a review, that review's, with nothing to
 * choose; on the Settings page, the one picked (`?repo=`, else your latest), null before nit has
 * reviewed anything. Everything else in Settings is nit's, the same for every repository.
 */
export type SettingsRepo = {
  review: string | null;
  choices: { value: string; label: string }[];
  choose?: (review: string) => void;
};

export const SettingsRepoContext = createContext<SettingsRepo>({ review: pageReview, choices: [] });

export const useSettingsRepo = () => use(SettingsRepoContext);

/** The name of the repository Settings shows; in a review, with nothing to choose, "This repository". */
export function useRepoName() {
  const { review, choices } = useSettingsRepo();
  return choices.find((c) => c.value === review)?.label ?? "This repository";
}

/** Which repository a section is for, beside it: only on the Settings page, where there's a choice. */
export function RepoPicker() {
  const { review, choices, choose } = useSettingsRepo();
  if (!choose || !review || !choices.length) return null;
  return <Select label="Repository" prefix="For" value={review} options={choices} onChange={choose} />;
}
