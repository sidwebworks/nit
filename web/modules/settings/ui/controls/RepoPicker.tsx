import { EVERYWHERE, reviewedScope } from "../../scopes";
import { useRepoName, useSettingsRepo } from "./layout";
import { ScopeSelect } from "./ScopeSelect";

/**
 * Which repository a page is for, of those nit has reviewed: what it shows is read from a checkout.
 * With `everywhere`, a page that also has choices for all of them lists that first, in a review too.
 */
export function RepoPicker({
  everywhere,
}: {
  everywhere?: { isShown: boolean; onChange: (isShown: boolean) => void };
}) {
  const { review, choices, choose } = useSettingsRepo();
  const name = useRepoName();
  if (!review || (!everywhere && !choose)) return null;
  const here = reviewedScope(review, name);
  const repos = choose ? choices.map((c) => reviewedScope(c.value, c.label)) : [here];
  return (
    <ScopeSelect
      label="Repository"
      shown={everywhere?.isShown ? EVERYWHERE : here}
      groupsFor={(typed) => {
        const query = typed.trim().toLowerCase();
        const all = everywhere ? [EVERYWHERE, ...repos] : repos;
        return [{ label: "", items: all.filter((scope) => scope.name.toLowerCase().includes(query)) }];
      }}
      placeholder="Find a repository…"
      empty="nit hasn't reviewed a repository of that name."
      onChange={(key) => {
        everywhere?.onChange(key === EVERYWHERE.key);
        if (key !== EVERYWHERE.key && key !== review) choose?.(key);
      }}
    />
  );
}
