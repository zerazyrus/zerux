import { part, plural, useGT } from "gt-react";
import { CheckIcon } from "lucide-react";
import { useState } from "react";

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
import type { SshTarget } from "./sftp-types";

const ALIAS_PREFIX = "alias:";

/** The alias of a choice that is not a saved host yet. */
export const pickedSshAlias = (id: string): string | null =>
  id.startsWith(ALIAS_PREFIX) ? id.slice(ALIAS_PREFIX.length) : null;

// A generated ~/.ssh/config can hold thousands of hosts.
const ROW_LIMIT = 50;

interface HostOption {
  readonly id: string;
  readonly label: string;
  readonly detail: string;
}

function matching(options: readonly HostOption[], query: string): HostOption[] {
  const needle = query.trim().toLowerCase();
  const rank = ({ label }: HostOption) => {
    const name = label.toLowerCase();
    if (name === needle) return 0;
    return name.startsWith(needle) ? 1 : name.includes(needle) ? 2 : 3;
  };
  return options
    .map((option) => ({ option, rank: rank(option) }))
    .filter((entry) => entry.rank < 3)
    .toSorted((a, b) => a.rank - b.rank)
    .map(({ option }) => option);
}

/** Picks a saved SSH host or an alias of ~/.ssh/config. */
export function SftpHostPicker({
  id,
  value,
  onChange,
  targets,
  aliases,
}: {
  id: string;
  value: string;
  onChange: (id: string) => void;
  targets: readonly SshTarget[];
  aliases: readonly string[];
}) {
  const gt = useGT();
  const [query, setQuery] = useState("");
  const saved = new Set(targets.flatMap(({ label, configHost }) => [label, configHost]));
  const options: HostOption[] = [
    ...targets.map(({ id: target, label, username, host, port }) => ({
      id: target,
      label,
      detail: `${username ? `${username}@` : ""}${host}:${port}`,
    })),
    ...aliases
      .filter((alias) => !saved.has(alias))
      .map((alias) => ({ id: ALIAS_PREFIX + alias, label: alias, detail: "~/.ssh/config" })),
  ];
  const selected = options.find((option) => option.id === value);
  const matches = matching(options, query);
  const shown = matches.slice(0, ROW_LIMIT);
  const count = matches.length - shown.length;

  return (
    <Combobox
      items={options}
      filteredItems={shown}
      autoHighlight
      value={selected ?? null}
      onValueChange={(next) => next && onChange(next.id)}
      onOpenChange={(open) => open && setQuery("")}
      itemToStringLabel={(option) => option.label}
    >
      <ComboboxTrigger id={id} render={<SelectButton />}>
        {selected ? selected.label : gt`Choose a saved SSH host`}
      </ComboboxTrigger>
      <ComboboxPopup>
        <ComboboxSearchInput
          placeholder={gt`Search hosts…`}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <ComboboxEmpty>{gt`No hosts match.`}</ComboboxEmpty>
        <ComboboxList>
          {shown.map((option) => (
            <ComboboxItem key={option.id} value={option}>
              {/* Two lines: a long address would leave no room for the host's name. */}
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate">{option.label}</span>
                <span className="truncate text-xs text-muted-foreground">{option.detail}</span>
              </span>
              {option.id === value ? <CheckIcon className="size-3.5" /> : null}
            </ComboboxItem>
          ))}
        </ComboboxList>
        {count > 0 ? (
          <div className="border-t border-border/60 px-3 py-2 text-xs text-muted-foreground">
            {gt`${plural({ count }, { one: part`${{ count }} more host. Search by name to find it.`, other: part`${{ count }} more hosts. Search by name to find one.` })}`}
          </div>
        ) : null}
      </ComboboxPopup>
    </Combobox>
  );
}
