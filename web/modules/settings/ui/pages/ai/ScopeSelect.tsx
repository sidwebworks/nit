import { Combobox } from "@base-ui/react/combobox";
import { useState } from "react";
import { Check, Folder, GitBranch, Globe, NavArrowDown, Search, Users } from "~/ui/icons";
import { MENU_ICON, MENU_ITEM, POPUP } from "~/ui/Menu";
import { EVERYWHERE, findScopes, type Scope } from "../../../ai-scopes";

const KINDS = {
  everywhere: { icon: Globe, says: "" },
  organization: { icon: Users, says: "Organization" },
  repository: { icon: GitBranch, says: "Repository" },
  folder: { icon: Folder, says: "Folder" },
};

type Group = { label: string; items: Scope[] };

/**
 * Picks whose AI choices show. Only scopes with choices of their own are listed; typing finds any
 * other, or names one, to give it some.
 */
export function ScopeSelect({
  shown,
  scopes,
  onChange,
}: {
  shown: Scope;
  scopes: Scope[];
  onChange: (key: string) => void;
}) {
  const [query, setQuery] = useState("");
  const found = findScopes([EVERYWHERE, ...scopes], query);
  // The one picked is listed before anything is chosen for it.
  const isListed = (s: Scope) => s.isSaved || s.key === shown.key;
  const groups: Group[] = [
    { label: "", items: found.filter((s) => s === EVERYWHERE) },
    { label: "Exceptions", items: found.filter((s) => s !== EVERYWHERE && isListed(s)) },
    { label: "Add an exception", items: query.trim() ? found.filter((s) => s !== EVERYWHERE && !isListed(s)) : [] },
  ].filter((g) => g.items.length);
  const ShownIcon = KINDS[shown.kind].icon;
  return (
    <Combobox.Root
      items={groups}
      value={shown}
      onValueChange={(scope: Scope | null) => scope && onChange(scope.key)}
      inputValue={query}
      onInputValueChange={setQuery}
      filter={null}
      itemToStringLabel={(scope: Scope) => scope.name}
      isItemEqualToValue={(a: Scope, b: Scope) => a.key === b.key}
      autoHighlight
    >
      <Combobox.Trigger
        aria-label="Whose choices"
        className="flex h-7 max-w-80 min-w-0 items-center gap-1.5 rounded-control bg-field pr-2 pl-2.5 text-left text-body text-ink inset-ring inset-ring-line data-popup-open:bg-selected hover:bg-hover"
      >
        <span className="shrink-0 text-ink-3">For</span>
        <ShownIcon aria-hidden width={14} height={14} className="shrink-0 text-ink-3" />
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
                aria-label="Find a scope"
                placeholder="Repository, organization or ~/folder…"
                className="min-w-0 flex-1 bg-transparent text-body text-ink outline-none placeholder:text-ink-3"
              />
            </div>
            <Combobox.Empty className="p-3 text-caption text-pretty text-ink-3 empty:hidden">
              Type a repository (acme/shop), an organization (acme) or a folder (~/work).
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
                    {(scope: Scope) => <ScopeRow key={scope.key} scope={scope} />}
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

function ScopeRow({ scope }: { scope: Scope }) {
  const { icon: Icon, says } = KINDS[scope.kind];
  return (
    <Combobox.Item value={scope} title={scope.name} className={`${MENU_ITEM} data-selected:text-ink`}>
      <span aria-hidden className={MENU_ICON}>
        <Icon />
      </span>
      <span className="min-w-0 flex-1 truncate">{scope.name}</span>
      {says ? <span className="shrink-0 text-caption text-ink-3">{says}</span> : null}
      <Combobox.ItemIndicator className="shrink-0 text-ink-2">
        <Check width={14} height={14} weight="bold" />
      </Combobox.ItemIndicator>
    </Combobox.Item>
  );
}
