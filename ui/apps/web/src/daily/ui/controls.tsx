import { Collapsible as CollapsiblePrimitive } from "@base-ui/react/collapsible";
import { Toggle } from "@base-ui/react/toggle";
import { ToggleGroup as ToggleGroupPrimitive } from "@base-ui/react/toggle-group";
import { createContext, use, type ComponentProps } from "react";

import { cn } from "~/lib/utils";
import { buttonSlot } from "./slot";

export { Checkbox } from "~/components/ui/checkbox";
export { Switch } from "~/components/ui/switch";

type ToggleLook = { variant?: "default" | "outline"; size?: "default" | "sm" | "xs" };
const ToggleLookContext = createContext<ToggleLook>({});

type ToggleGroupProps = Omit<
  ComponentProps<typeof ToggleGroupPrimitive>,
  "value" | "defaultValue" | "onValueChange" | "multiple"
> &
  ToggleLook &
  (
    | { type: "single"; value: string; onValueChange: (value: string) => void }
    | { type: "multiple"; value: string[]; onValueChange: (value: string[]) => void }
  );

export function ToggleGroup({
  type,
  value,
  onValueChange,
  variant,
  size,
  className,
  children,
  ...props
}: ToggleGroupProps) {
  return (
    <ToggleGroupPrimitive
      data-slot="toggle-group"
      multiple={type === "multiple"}
      value={type === "multiple" ? value : value === "" ? [] : [value]}
      onValueChange={(next: string[]) =>
        type === "multiple" ? onValueChange(next) : onValueChange(next[0] ?? "")
      }
      className={cn(
        "flex w-fit items-center rounded-md",
        variant === "outline" && "shadow-xs",
        className,
      )}
      {...props}
    >
      <ToggleLookContext value={{ ...(variant && { variant }), ...(size && { size }) }}>
        {children}
      </ToggleLookContext>
    </ToggleGroupPrimitive>
  );
}

export function ToggleGroupItem({
  className,
  ...props
}: ComponentProps<typeof Toggle> & { value: string }) {
  const { variant, size } = use(ToggleLookContext);
  return (
    <Toggle
      data-slot="toggle-group-item"
      className={cn(
        "inline-flex h-9 w-auto min-w-0 shrink-0 cursor-pointer items-center justify-center gap-2 bg-transparent px-3 text-sm font-medium whitespace-nowrap outline-none transition-[color,box-shadow] first:rounded-l-md last:rounded-r-md hover:bg-muted hover:text-muted-foreground focus-visible:z-10 focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50 data-pressed:bg-accent data-pressed:text-accent-foreground [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
        variant === "outline" &&
          "border border-l-0 border-input first:border-l hover:bg-accent hover:text-accent-foreground",
        size === "sm" && "h-8",
        size === "xs" && "h-6 px-2 text-xs",
        className,
      )}
      {...props}
    />
  );
}

export const Collapsible = CollapsiblePrimitive.Root;

export function CollapsibleTrigger({
  asChild,
  children,
  ...props
}: ComponentProps<typeof CollapsiblePrimitive.Trigger> & { asChild?: boolean }) {
  return <CollapsiblePrimitive.Trigger {...props} {...buttonSlot(asChild, children)} />;
}

export const CollapsibleContent = CollapsiblePrimitive.Panel;
