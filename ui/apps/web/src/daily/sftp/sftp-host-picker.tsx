import { part, plural, useGT } from "gt-react";
import { Check, ChevronDown } from "lucide-react";
import { useState } from "react";

import { Button } from "../ui/button";
import { Command, CommandEmpty, CommandInput, CommandItem, CommandList } from "../ui/command";
import { Popover, PopoverContent, PopoverTrigger } from "../ui/overlays";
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
  const [open, setOpen] = useState(false);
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
  const matches = open ? matching(options, query) : [];
  const count = Math.max(0, matches.length - ROW_LIMIT);

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (next) setQuery("");
      }}
    >
      <PopoverTrigger asChild>
        <Button
          id={id}
          type="button"
          variant="outline"
          role="combobox"
          aria-expanded={open}
          className="w-full justify-between"
        >
          <span className="min-w-0 truncate">
            {selected ? selected.label : gt`Choose a saved SSH host`}
          </span>
          <ChevronDown className="opacity-50" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-[min(20rem,calc(100vw-1rem))]">
        <Command>
          <CommandInput
            autoFocus
            value={query}
            onValueChange={setQuery}
            placeholder={gt`Search hosts…`}
          />
          <CommandList>
            <CommandEmpty>{gt`No hosts match.`}</CommandEmpty>
            {matches.slice(0, ROW_LIMIT).map((option) => (
              <CommandItem
                key={option.id}
                value={option.id}
                onSelect={() => {
                  setOpen(false);
                  onChange(option.id);
                }}
              >
                {/* Two lines: a long address would leave no room for the host's name. */}
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate">{option.label}</span>
                  <span className="truncate text-xs text-muted-foreground">{option.detail}</span>
                </span>
                {option.id === value && <Check aria-hidden className="size-3.5 shrink-0" />}
              </CommandItem>
            ))}
          </CommandList>
          {count > 0 && (
            <div className="border-t border-border px-3 py-2 text-xs text-muted-foreground">
              {gt`${plural({ count }, { one: part`${{ count }} more host. Search by name to find it.`, other: part`${{ count }} more hosts. Search by name to find one.` })}`}
            </div>
          )}
        </Command>
      </PopoverContent>
    </Popover>
  );
}
