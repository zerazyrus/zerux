import { CheckIcon, GitBranchIcon } from "lucide-react";
import { useGT } from "gt-react";
import { useState } from "react";

import { Button } from "~/components/ui/button";
import {
  Combobox,
  ComboboxEmpty,
  ComboboxItem,
  ComboboxList,
  ComboboxPopup,
  ComboboxSearchInput,
  ComboboxTrigger,
} from "~/components/ui/combobox";
import { SelectButton } from "~/components/ui/select";
import type { GitGraphBranch } from "./git-graph-types";

const MAX_LISTED_BRANCHES = 300;

export function GitGraphBranchPicker({
  branches,
  selectedRefs,
  showRemoteBranches,
  onChange,
}: {
  branches: readonly GitGraphBranch[];
  selectedRefs: string[] | null;
  showRemoteBranches: boolean;
  onChange: (refs: string[] | null) => void;
}) {
  const gt = useGT();
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();
  const visible = branches
    .filter(
      (branch) =>
        (showRemoteBranches || !branch.remote) &&
        (!needle || branch.name.toLowerCase().includes(needle)),
    )
    .slice(0, MAX_LISTED_BRANCHES)
    .map((branch) => branch.fullName);
  const nameOf = (fullName: string) =>
    branches.find((branch) => branch.fullName === fullName)?.name ?? fullName;
  const selected = selectedRefs ?? [];
  const label =
    selected.length === 0
      ? gt`All branches`
      : selected.length === 1
        ? nameOf(selected[0] ?? "")
        : gt`${{ count: selected.length }} branches`;

  return (
    <Combobox
      multiple
      items={visible}
      filteredItems={visible}
      value={selected}
      onValueChange={(next) => onChange(next.length > 0 ? next : null)}
      onOpenChange={(open) => open && setQuery("")}
      itemToStringLabel={nameOf}
    >
      <ComboboxTrigger
        className="w-44 min-w-24 shrink"
        aria-label={gt`Branches shown in the graph`}
        render={<SelectButton size="sm" />}
      >
        {label}
      </ComboboxTrigger>
      <ComboboxPopup className="w-72">
        <ComboboxSearchInput
          placeholder={gt`Search branches...`}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <ComboboxEmpty>{gt`No branches match.`}</ComboboxEmpty>
        <ComboboxList>
          {visible.map((fullName) => (
            <ComboboxItem key={fullName} value={fullName}>
              <GitBranchIcon className="size-3.5" />
              <span className="min-w-0 flex-1 truncate">{nameOf(fullName)}</span>
              {selected.includes(fullName) ? <CheckIcon className="size-3.5" /> : null}
            </ComboboxItem>
          ))}
        </ComboboxList>
        {selected.length > 0 ? (
          <div className="border-t border-border/60 p-1">
            <Button
              variant="ghost-muted"
              size="sm"
              className="w-full justify-start"
              onClick={() => onChange(null)}
            >
              {gt`Show all`}
            </Button>
          </div>
        ) : null}
      </ComboboxPopup>
    </Combobox>
  );
}
