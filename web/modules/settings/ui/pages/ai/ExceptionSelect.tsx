import { Combobox } from "@base-ui/react/combobox";
import { useState } from "react";
import { Check, NavArrowDown, Search } from "~/ui/icons";
import { MENU_ITEM, POPUP } from "~/ui/Menu";

/** What can have AI choices of its own: a repository (`acme/shop`), an organization or a folder. */
export type Place = {
  value: string;
  name: string;
  /** It has them: an exception to every repository's. */
  isException: boolean;
};

/** A place's name as it is read: github.com goes unsaid, and so does your home folder's path. */
export function placeName(key: string) {
  const name = key.replace(/^github\.com\//, "").replace(/^\/(Users|home)\/[^/]+/, "~");
  // A host and an owner, with no repository: the organization.
  return /^[^/~]+\.[^/]+\/[^/]+$/.test(key) ? `All of ${name}` : name;
}

type Group = { label: string; items: Place[] };

/**
 * Picks whose AI choices show: every repository's, or an exception's. Only exceptions are listed;
 * typing finds any other place, to make it one.
 */
export function ExceptionSelect({
  value,
  every,
  places,
  onChange,
}: {
  value: string;
  every: Place;
  places: Place[];
  onChange: (value: string) => void;
}) {
  const [query, setQuery] = useState("");
  const shown = places.find((p) => p.value === value) ?? every;
  // The one picked is listed before anything is chosen for it.
  const isListed = (p: Place) => p.isException || p === shown;
  const exceptions = places.filter(isListed);
  const others = places.filter((p) => !isListed(p));
  const groups: Group[] = [
    { label: "", items: [every] },
    { label: "Exceptions", items: exceptions },
    { label: "Add an exception", items: query.trim() ? others : [] },
  ].filter((g) => g.items.length);
  return (
    <Combobox.Root
      items={groups}
      value={shown}
      onValueChange={(place: Place | null) => place && onChange(place.value)}
      inputValue={query}
      onInputValueChange={setQuery}
      itemToStringLabel={(place: Place) => place.name}
      isItemEqualToValue={(a: Place, b: Place) => a.value === b.value}
      autoHighlight
    >
      <Combobox.Trigger
        aria-label="Whose choices"
        className="flex h-7 max-w-80 min-w-0 items-center gap-1.5 rounded-control bg-field pr-2 pl-2.5 text-left text-body text-ink inset-ring inset-ring-line data-popup-open:bg-selected hover:bg-hover"
      >
        <span className="shrink-0 text-ink-3">For</span>
        <span className="min-w-0 flex-1 truncate">{shown.name}</span>
        <NavArrowDown aria-hidden width={14} height={14} className="shrink-0 text-ink-3" />
      </Combobox.Trigger>
      <Combobox.Portal>
        <Combobox.Positioner align="end" sideOffset={4} collisionPadding={8} className="z-[60] outline-none">
          <Combobox.Popup
            aria-label="Whose choices"
            className={`flex max-h-[min(380px,var(--available-height))] w-80 max-w-[var(--available-width)] flex-col ${POPUP}`}
          >
            <div className="flex h-9 shrink-0 items-center gap-2 px-3 shadow-hairline-b">
              <Search aria-hidden width={14} height={14} className="shrink-0 text-ink-3" />
              <Combobox.Input
                aria-label="Find a repository"
                placeholder="Find a repository to add…"
                className="min-w-0 flex-1 bg-transparent text-body text-ink outline-none placeholder:text-ink-3"
              />
            </div>
            <Combobox.Empty className="p-3 text-caption text-pretty text-ink-3 empty:hidden">
              Nothing by that name. A repository is found here once nit has reviewed it.
            </Combobox.Empty>
            <Combobox.List className="min-h-0 overflow-y-auto overscroll-y-none p-1 outline-none data-empty:hidden">
              {(group: Group) => (
                <Combobox.Group key={group.label} items={group.items}>
                  {group.label ? (
                    <Combobox.GroupLabel className="px-2 pt-2 pb-1 text-caption text-ink-3">
                      {group.label}
                    </Combobox.GroupLabel>
                  ) : null}
                  <Combobox.Collection>
                    {(place: Place) => (
                      <Combobox.Item
                        key={place.value}
                        value={place}
                        title={place.name}
                        className={`${MENU_ITEM} data-selected:text-ink`}
                      >
                        <span className="min-w-0 flex-1 truncate">{place.name}</span>
                        <Combobox.ItemIndicator className="shrink-0 text-ink-2">
                          <Check width={14} height={14} weight="bold" />
                        </Combobox.ItemIndicator>
                      </Combobox.Item>
                    )}
                  </Combobox.Collection>
                </Combobox.Group>
              )}
            </Combobox.List>
          </Combobox.Popup>
        </Combobox.Positioner>
      </Combobox.Portal>
    </Combobox.Root>
  );
}
