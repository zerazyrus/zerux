import { ContextMenu as ContextMenuPrimitive } from "@base-ui/react/context-menu";
import { Menu as MenuPrimitive } from "@base-ui/react/menu";
import type { ComponentProps } from "react";

import {
  Menu,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuSub,
  MenuSubPopup,
  MenuSubTrigger,
} from "~/components/ui/menu";
import { usePortalContainer } from "~/components/ui/portal-container";
import { cn } from "~/lib/utils";
import { buttonSlot, slot } from "./slot";

function Item({
  onSelect,
  ...props
}: Omit<ComponentProps<typeof MenuItem>, "onSelect" | "onClick"> & { onSelect?: () => void }) {
  return <MenuItem onClick={() => onSelect?.()} {...props} />;
}

export {
  Menu as DropdownMenu,
  Item as DropdownMenuItem,
  MenuPopup as DropdownMenuContent,
  MenuSeparator as DropdownMenuSeparator,
};

export function DropdownMenuTrigger({
  asChild,
  children,
  ...props
}: ComponentProps<typeof MenuPrimitive.Trigger> & { asChild?: boolean }) {
  return <MenuPrimitive.Trigger {...props} {...buttonSlot(asChild, children)} />;
}

/** The parts of a right-click menu are the parts of a menu; only its opening differs. */
export const ContextMenu = ContextMenuPrimitive.Root;
export {
  Item as ContextMenuItem,
  MenuSeparator as ContextMenuSeparator,
  MenuSub as ContextMenuSub,
  MenuSubPopup as ContextMenuSubContent,
  MenuSubTrigger as ContextMenuSubTrigger,
};

export function ContextMenuTrigger({
  asChild,
  children,
  ...props
}: ComponentProps<typeof ContextMenuPrimitive.Trigger> & { asChild?: boolean }) {
  return <ContextMenuPrimitive.Trigger {...props} {...slot(asChild, children)} />;
}

export function ContextMenuContent({ className, children }: ComponentProps<"div">) {
  return (
    <ContextMenuPrimitive.Portal container={usePortalContainer()}>
      <ContextMenuPrimitive.Positioner className="z-[130]">
        <ContextMenuPrimitive.Popup
          className={cn(
            "dropdown-glass max-h-(--available-height) min-w-44 origin-(--transform-origin) overflow-y-auto rounded-lg p-1 shadow-lg outline-none [-webkit-app-region:no-drag]",
            className,
          )}
        >
          {children}
        </ContextMenuPrimitive.Popup>
      </ContextMenuPrimitive.Positioner>
    </ContextMenuPrimitive.Portal>
  );
}
