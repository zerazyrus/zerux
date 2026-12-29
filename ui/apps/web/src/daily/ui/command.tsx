import { SearchIcon } from "lucide-react";
import {
  createContext,
  use,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type KeyboardEvent,
} from "react";

import { cn } from "~/lib/utils";

const ITEM = '[role="option"]:not([aria-disabled="true"])';

const HighlightContext = createContext<{
  highlighted: string | null;
  highlight: (value: string) => void;
}>({ highlighted: null, highlight: () => {} });

/** A search field over a list the caller filters: the arrows move the highlight, Enter picks. */
export function Command({ className, ...props }: ComponentProps<"div">) {
  const root = useRef<HTMLDivElement>(null);
  const [highlighted, highlight] = useState<string | null>(null);
  const items = () => [...(root.current?.querySelectorAll<HTMLElement>(ITEM) ?? [])];
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- the first match is highlighted once a search removes the highlighted one
  useLayoutEffect(() => {
    const values = items().map((item) => item.dataset["value"] ?? "");
    if (highlighted === null || !values.includes(highlighted)) {
      const first = values[0] ?? null;
      if (first !== highlighted) highlight(first);
    }
  });
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.nativeEvent.isComposing) return;
    const all = items();
    const at = all.findIndex((item) => item.dataset["value"] === highlighted);
    if (event.key === "Enter") {
      event.preventDefault();
      all[at]?.click();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const next =
        all[Math.min(all.length - 1, Math.max(0, at + (event.key === "ArrowDown" ? 1 : -1)))];
      if (next) {
        highlight(next.dataset["value"] ?? null);
        next.scrollIntoView({ block: "nearest" });
      }
    }
  };
  return (
    <HighlightContext value={{ highlighted, highlight }}>
      {/* oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- keys come from the search field inside */}
      <div
        ref={root}
        onKeyDown={onKeyDown}
        className={cn("flex w-full flex-col overflow-hidden", className)}
        {...props}
      />
    </HighlightContext>
  );
}

export function CommandInput({
  className,
  onValueChange,
  ...props
}: Omit<ComponentProps<"input">, "onChange"> & { onValueChange: (value: string) => void }) {
  return (
    <div className="flex items-center border-b border-border px-3">
      <SearchIcon className="mr-2 size-4 shrink-0 opacity-50" />
      <input
        role="combobox"
        aria-expanded
        aria-label={props.placeholder}
        onChange={(event) => onValueChange(event.currentTarget.value)}
        className={cn(
          "h-10 w-full bg-transparent py-3 text-sm outline-none placeholder:text-muted-foreground",
          className,
        )}
        {...props}
      />
    </div>
  );
}

export function CommandList({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      role="listbox"
      className={cn(
        "group/list max-h-[min(400px,60vh)] overflow-x-hidden overflow-y-auto p-1",
        className,
      )}
      {...props}
    />
  );
}

/** Shown while the list has no items. */
export function CommandEmpty({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      className={cn(
        "py-6 text-center text-sm text-muted-foreground group-has-[[role=option]]/list:hidden",
        className,
      )}
      {...props}
    />
  );
}

export function CommandItem({
  value,
  disabled = false,
  onSelect,
  className,
  ...props
}: Omit<ComponentProps<"div">, "onSelect"> & {
  value: string;
  disabled?: boolean | undefined;
  onSelect: () => void;
}) {
  const { highlighted, highlight } = use(HighlightContext);
  const id = useId();
  return (
    // oxlint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/interactive-supports-focus -- Command handles the keys
    <div
      id={id}
      role="option"
      aria-selected={highlighted === value}
      aria-disabled={disabled}
      data-value={value}
      onPointerMove={() => !disabled && highlight(value)}
      onClick={() => !disabled && onSelect()}
      className={cn(
        "flex cursor-pointer items-center gap-2 rounded-sm px-2 py-1.5 text-sm outline-none select-none aria-disabled:pointer-events-none aria-disabled:opacity-50 aria-selected:bg-accent aria-selected:text-accent-foreground [&_svg]:pointer-events-none [&_svg]:shrink-0",
        className,
      )}
      {...props}
    />
  );
}
