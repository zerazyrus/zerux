import { useMemo, useState } from "react";
import { Check, ChevronDown, X } from "lucide-react";
import { Command, CommandEmpty, CommandInput, CommandItem, CommandList } from "../ui/command";
import { Popover, PopoverContent, PopoverTrigger } from "../ui/overlays";
import { cn } from "~/lib/utils";
import { translate } from "./pms-i18n";
import { foldPmsText, type PmsPickOption } from "./pms-picker";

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
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const shown = useMemo(() => {
    const needle = foldPmsText(query.trim());
    return needle
      ? options.filter((option) => foldPmsText(option.label).includes(needle))
      : options;
  }, [options, query]);
  const first = options.find((option) => option.value === values[0]);
  const summary =
    values.length === 0
      ? allLabel
      : values.length === 1
        ? (first?.label ?? values[0])
        : `${first?.label ?? values[0]} +${values.length - 1}`;

  const toggle = (value: string): void =>
    onChange(values.includes(value) ? values.filter((v) => v !== value) : [...values, value]);

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) {
          setQuery("");
        }
      }}
    >
      <PopoverTrigger asChild>
        <button
          type="button"
          role="combobox"
          aria-expanded={open}
          aria-label={ariaLabel}
          title={values.map((v) => options.find((o) => o.value === v)?.label ?? v).join(", ")}
          className={cn(
            "flex h-8 min-w-0 items-center justify-between gap-2 rounded-md border border-input bg-transparent px-3 text-[13px] whitespace-nowrap shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30 dark:hover:bg-input/50",
            className,
          )}
        >
          <span className={cn("min-w-0 truncate", values.length === 0 && "text-muted-foreground")}>
            {summary}
          </span>
          <ChevronDown className="size-4 shrink-0 opacity-50" />
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        className="w-[min(360px,calc(100vw-1rem))] min-w-[var(--anchor-width)] p-0"
      >
        <Command>
          <CommandInput
            autoFocus
            value={query}
            onValueChange={setQuery}
            placeholder={translate("pickSearch", "Search…")}
            className="text-[13px]"
          />
          <CommandList className="max-h-72">
            <CommandEmpty className="py-4 text-center text-[13px] text-muted-foreground">
              {translate("pickEmpty", "No match")}
            </CommandEmpty>
            {values.length > 0 ? (
              <CommandItem
                value="__clear__"
                className="text-[13px] text-muted-foreground"
                onSelect={() => onChange([])}
              >
                <X className="size-3.5" />
                {translate("dashboard.clearPicks", "Clear: {{label}}", {
                  label: allLabel,
                })}
              </CommandItem>
            ) : null}
            {shown.map((option) => (
              <CommandItem
                key={option.value}
                value={option.value}
                className="text-[13px]"
                onSelect={() => toggle(option.value)}
              >
                <span className="flex min-w-0 flex-1 items-center truncate">
                  {option.node ?? option.label}
                </span>
                <Check
                  className={cn(
                    "size-3.5",
                    values.includes(option.value) ? "opacity-100" : "opacity-0",
                  )}
                />
              </CommandItem>
            ))}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
