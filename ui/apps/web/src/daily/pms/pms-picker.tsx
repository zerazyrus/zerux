import { CheckIcon } from "lucide-react";
import { useState, type ReactNode } from "react";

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
import { cn } from "~/lib/utils";
import { PmsStatusLabel } from "./pms-status-label";
import { pmsText } from "./pms-text";
import type { PmsStatusOption } from "./pms-types";

export type PmsPickOption = {
  value: string;
  /** Searched text; also shown when `node` is absent. */
  label: string;
  node?: ReactNode;
  disabled?: boolean;
};

/** Status values as picker rows with their PMS color dot, searchable by the PMS label. */
export function pmsStatusPicks(
  statuses: readonly string[],
  options: PmsStatusOption[] | undefined,
): PmsPickOption[] {
  return statuses.map((status) => ({
    value: status,
    label: options?.find((option) => option.value === status)?.label ?? status,
    node: <PmsStatusLabel status={status} options={options} />,
  }));
}

/** "Đang kiểm thử" and "dang kiem thu" match: people type PMS values without accents. */
export function foldPmsText(text: string): string {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/[đĐ]/g, "d")
    .toLowerCase();
}

/** PMS picklist: a select with a search box, since PMS lists run to dozens of values. */
export function PmsPicker({
  value,
  onChange,
  options,
  placeholder,
  display,
  disabled,
  className,
  ariaLabel,
  emptyText,
  onClear,
  onOpen,
  onClose,
  onSearch,
}: {
  value: string;
  onChange: (value: string) => void;
  options: readonly PmsPickOption[];
  placeholder?: string | undefined;
  /** Trigger content when the selected value is not one of `options` (e.g. "All statuses"). */
  display?: ReactNode;
  disabled?: boolean | undefined;
  className?: string;
  ariaLabel?: string;
  /** Shown instead of "No match", e.g. while the options load. */
  emptyText?: string | undefined;
  /** Lets the value be emptied again. */
  onClear?: () => void;
  onOpen?: () => void;
  onClose?: () => void;
  /** Set when `options` already answer the query, which the server searched. */
  onSearch?: (query: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const selected = options.find((option) => option.value === value);
  const needle = foldPmsText(query.trim());
  const shown =
    needle && !onSearch
      ? options.filter((option) => foldPmsText(option.label).includes(needle))
      : options;

  const changeOpen = (next: boolean): void => {
    setOpen(next);
    if (next) {
      setQuery("");
      onOpen?.();
    } else {
      onClose?.();
    }
  };

  return (
    <Combobox
      open={open}
      items={options}
      filteredItems={shown}
      autoHighlight
      value={selected ?? null}
      onValueChange={(next) => next && onChange(next.value)}
      onOpenChange={changeOpen}
      itemToStringLabel={(option) => option.label}
    >
      <ComboboxTrigger
        disabled={disabled}
        aria-label={ariaLabel}
        className={className}
        render={<SelectButton size="sm" />}
      >
        {selected && !onSearch ? (
          (selected.node ?? selected.label)
        ) : (
          <span className={cn(!display && "text-placeholder")}>
            {display ?? placeholder ?? pmsText("Choose…")}
          </span>
        )}
      </ComboboxTrigger>
      <ComboboxPopup className="w-72">
        <ComboboxSearchInput
          placeholder={pmsText("Search…")}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            onSearch?.(event.target.value);
          }}
        />
        <ComboboxEmpty>{emptyText ?? pmsText("No match")}</ComboboxEmpty>
        <ComboboxList>
          {shown.map((option) => (
            <ComboboxItem key={option.value} value={option} disabled={option.disabled}>
              <span className="min-w-0 flex-1 truncate">{option.node ?? option.label}</span>
              {option.value === value ? <CheckIcon className="size-3.5" /> : null}
            </ComboboxItem>
          ))}
        </ComboboxList>
        {onClear && value ? (
          <div className="border-t border-border/60 p-1">
            <Button
              variant="ghost-muted"
              size="sm"
              className="w-full justify-start"
              onClick={() => {
                onClear();
                changeOpen(false);
              }}
            >
              {pmsText("Clear")}
            </Button>
          </div>
        ) : null}
      </ComboboxPopup>
    </Combobox>
  );
}
