import { CheckIcon } from "lucide-react";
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
import { cn } from "~/lib/utils";
import { foldPmsText, type PmsPickOption } from "./pms-picker";
import { pmsText } from "./pms-text";

/** PMS multi-select filter: nothing picked means all, like the dashboard filters on the web. */
export function PmsMultiPicker({
  values,
  onChange,
  options,
  allLabel,
  className,
  ariaLabel,
}: {
  values: readonly string[];
  onChange: (values: string[]) => void;
  options: readonly PmsPickOption[];
  /** Trigger text with nothing picked. */
  allLabel: string;
  className?: string;
  ariaLabel?: string;
}) {
  const [query, setQuery] = useState("");
  const needle = foldPmsText(query.trim());
  const shown = needle
    ? options.filter((option) => foldPmsText(option.label).includes(needle))
    : options;
  const labelOf = (value: string) =>
    options.find((option) => option.value === value)?.label ?? value;
  const [first] = values;
  const summary =
    first === undefined
      ? allLabel
      : values.length === 1
        ? labelOf(first)
        : `${labelOf(first)} +${values.length - 1}`;

  return (
    <Combobox
      multiple
      items={options}
      filteredItems={shown}
      value={options.filter((option) => values.includes(option.value))}
      onValueChange={(next) => onChange(next.map((option) => option.value))}
      onOpenChange={(open) => open && setQuery("")}
      itemToStringLabel={(option) => option.label}
    >
      <ComboboxTrigger
        aria-label={ariaLabel}
        title={values.map(labelOf).join(", ")}
        className={className}
        render={<SelectButton size="sm" />}
      >
        <span className={cn(first === undefined && "text-muted-foreground")}>{summary}</span>
      </ComboboxTrigger>
      <ComboboxPopup anchor={undefined} className="w-72">
        <ComboboxSearchInput
          placeholder={pmsText("Search…")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <ComboboxEmpty>{pmsText("No match")}</ComboboxEmpty>
        <ComboboxList>
          {shown.map((option) => (
            <ComboboxItem key={option.value} value={option}>
              <span className="min-w-0 flex-1 truncate">{option.node ?? option.label}</span>
              {values.includes(option.value) ? <CheckIcon className="size-3.5" /> : null}
            </ComboboxItem>
          ))}
        </ComboboxList>
        {values.length > 0 ? (
          <div className="border-t border-border/60 p-1">
            <Button
              variant="ghost-muted"
              size="sm"
              className="w-full justify-start"
              onClick={() => onChange([])}
            >
              {pmsText("Clear: {{label}}", { label: allLabel })}
            </Button>
          </div>
        ) : null}
      </ComboboxPopup>
    </Combobox>
  );
}
