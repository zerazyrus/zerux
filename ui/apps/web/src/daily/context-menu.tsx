import { ContextMenu as ContextMenuPrimitive } from "@base-ui/react/context-menu";
import type { ComponentProps } from "react";

import {
  MenuItem,
  MenuSeparator,
  MenuSub,
  MenuSubPopup,
  MenuSubTrigger,
} from "~/components/ui/menu";
import { usePortalContainer } from "~/components/ui/portal-container";
import { cn } from "~/lib/utils";

/** The parts of a right-click menu are the parts of a menu; only its opening differs. */
export const ContextMenu = ContextMenuPrimitive.Root;
export const ContextMenuTrigger = ContextMenuPrimitive.Trigger;
export {
  MenuItem as ContextMenuItem,
  MenuSeparator as ContextMenuSeparator,
  MenuSub as ContextMenuSub,
  MenuSubPopup as ContextMenuSubContent,
  MenuSubTrigger as ContextMenuSubTrigger,
};

export function ContextMenuContent({ className, children }: ComponentProps<"div">) {
  return (
    <ContextMenuPrimitive.Portal container={usePortalContainer()}>
      <ContextMenuPrimitive.Positioner className="z-[130]">
        <ContextMenuPrimitive.Popup
          className={cn(
            "dropdown-glass relative flex max-w-[calc(100vw-2rem)] min-w-[min(10rem,calc(100vw-2rem))] origin-(--transform-origin) rounded-lg shadow-[0_16px_40px_-18px_rgb(0_0_0/55%)] outline-none [-webkit-app-region:no-drag] dark:shadow-[0_18px_44px_-18px_rgb(0_0_0/80%)]",
            className,
          )}
        >
          <div className="max-h-(--available-height) w-full overflow-y-auto p-1">{children}</div>
        </ContextMenuPrimitive.Popup>
      </ContextMenuPrimitive.Positioner>
    </ContextMenuPrimitive.Portal>
  );
}
