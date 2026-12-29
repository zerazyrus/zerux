import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import { Popover as PopoverPrimitive } from "@base-ui/react/popover";
import { useGT } from "gt-react";
import { XIcon } from "lucide-react";
import type { ComponentProps, ReactNode } from "react";

import { usePortalContainer } from "~/components/ui/portal-container";
import {
  Tooltip,
  TooltipPopup,
  TooltipTrigger as TooltipTriggerPart,
} from "~/components/ui/tooltip";
import { cn } from "~/lib/utils";
import { buttonSlot, slot } from "./slot";

const BACKDROP_CLASS =
  "fixed inset-0 z-50 bg-black/55 transition-opacity duration-200 [-webkit-app-region:no-drag] data-ending-style:opacity-0 data-starting-style:opacity-0";
const SURFACE_CLASS =
  "border-border bg-popover text-foreground shadow-[0_20px_60px_rgba(0,0,0,0.28)] outline-none [-webkit-app-region:no-drag] dark:shadow-[0_24px_72px_rgba(0,0,0,0.55)]";

export const Dialog = DialogPrimitive.Root;

function CloseCorner() {
  const gt = useGT();
  return (
    <DialogPrimitive.Close
      aria-label={gt({ context: "button, closes the dialog" })`Close`}
      className="absolute top-4 right-4 cursor-pointer rounded-xs opacity-70 outline-none transition-opacity hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-[3px] focus-visible:ring-ring/50 [&_svg]:size-4"
    >
      <XIcon />
    </DialogPrimitive.Close>
  );
}

function Surface({
  className,
  children,
  showCloseButton = true,
  ...props
}: DialogPrimitive.Popup.Props & { showCloseButton?: boolean }) {
  return (
    <DialogPrimitive.Portal container={usePortalContainer()}>
      <DialogPrimitive.Backdrop forceRender className={BACKDROP_CLASS} />
      <DialogPrimitive.Popup className={className} {...props}>
        {children}
        {showCloseButton ? <CloseCorner /> : null}
      </DialogPrimitive.Popup>
    </DialogPrimitive.Portal>
  );
}

export function DialogContent({
  className,
  ...props
}: Omit<DialogPrimitive.Popup.Props, "className"> & {
  className?: string;
  showCloseButton?: boolean;
}) {
  return (
    <Surface
      className={cn(
        "fixed top-1/2 left-1/2 z-50 grid w-full max-w-[calc(100%-2rem)] -translate-x-1/2 -translate-y-1/2 grid-cols-[minmax(0,1fr)] gap-4 rounded-lg border p-6 transition-[scale,opacity] duration-200 data-ending-style:scale-95 data-ending-style:opacity-0 data-starting-style:scale-95 data-starting-style:opacity-0 sm:max-w-lg",
        SURFACE_CLASS,
        className,
      )}
      {...props}
    />
  );
}

export function DialogHeader({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-header"
      className={cn("flex flex-col gap-2 text-left", className)}
      {...props}
    />
  );
}

export function DialogFooter({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-footer"
      className={cn("flex flex-col-reverse gap-2 sm:flex-row sm:justify-end", className)}
      {...props}
    />
  );
}

export function DialogTitle({ className, ...props }: ComponentProps<typeof DialogPrimitive.Title>) {
  return (
    <DialogPrimitive.Title
      className={cn("text-lg leading-snug font-semibold break-words", className)}
      {...props}
    />
  );
}

export function DialogDescription({
  className,
  ...props
}: ComponentProps<typeof DialogPrimitive.Description>) {
  return (
    <DialogPrimitive.Description
      className={cn("text-sm text-muted-foreground", className)}
      {...props}
    />
  );
}

/** A dialog along the window's right edge. */
export function SheetContent({
  className,
  ...props
}: Omit<DialogPrimitive.Popup.Props, "className"> & {
  className?: string;
  showCloseButton?: boolean;
}) {
  return (
    <Surface
      className={cn(
        "fixed inset-y-0 right-0 z-50 flex h-full w-3/4 flex-col border-l transition-transform duration-300 ease-out data-ending-style:translate-x-full data-ending-style:duration-200 data-starting-style:translate-x-full motion-reduce:transition-none sm:max-w-[560px]",
        SURFACE_CLASS,
        className,
      )}
      {...props}
    />
  );
}

export const Popover = PopoverPrimitive.Root;

export function PopoverTrigger({
  asChild,
  children,
  ...props
}: ComponentProps<typeof PopoverPrimitive.Trigger> & { asChild?: boolean }) {
  return <PopoverPrimitive.Trigger {...props} {...buttonSlot(asChild, children)} />;
}

export function PopoverContent({
  className,
  align = "center",
  side = "bottom",
  sideOffset = 4,
  ...props
}: Omit<PopoverPrimitive.Popup.Props, "className"> &
  Pick<PopoverPrimitive.Positioner.Props, "align" | "side" | "sideOffset"> & {
    className?: string;
  }) {
  return (
    <PopoverPrimitive.Portal container={usePortalContainer()}>
      <PopoverPrimitive.Positioner
        align={align}
        side={side}
        sideOffset={sideOffset}
        className="z-[130]"
      >
        <PopoverPrimitive.Popup
          className={cn(
            "dropdown-glass max-h-(--available-height) max-w-(--available-width) origin-(--transform-origin) overflow-hidden rounded-md text-popover-foreground outline-none transition-[scale,opacity] [-webkit-app-region:no-drag] data-ending-style:scale-95 data-ending-style:opacity-0 data-starting-style:scale-95 data-starting-style:opacity-0",
            className,
          )}
          {...props}
        />
      </PopoverPrimitive.Positioner>
    </PopoverPrimitive.Portal>
  );
}

export { Tooltip };

export function TooltipTrigger({
  asChild,
  children,
  ...props
}: ComponentProps<typeof TooltipTriggerPart> & { asChild?: boolean }) {
  return <TooltipTriggerPart {...props} {...slot(asChild, children)} />;
}

export function TooltipContent({
  children,
  ...props
}: Omit<ComponentProps<typeof TooltipPopup>, "children"> & { children: ReactNode }) {
  return <TooltipPopup {...props}>{children}</TooltipPopup>;
}
