import { Dialog, DialogDescription, DialogPopup, DialogTitle } from "~/components/ui/dialog";
import { PmsItemBody } from "./pms-item-body";
import { pmsText } from "./pms-text";
import type { PmsItem } from "./pms-types";

/** One PMS ticket or task in a large dialog over the tasks. */
export function PmsItemDialog({
  item,
  onClose,
  onChanged,
}: {
  item: PmsItem | null;
  onClose: () => void;
  onChanged: () => void;
}) {
  return (
    <Dialog open={item !== null} onOpenChange={(open) => !open && onClose()}>
      <DialogPopup
        className="h-[min(56rem,calc(100dvh-5rem))] max-w-6xl overflow-hidden"
        closeButtonSize="icon-sm"
      >
        <DialogTitle className="sr-only">{item?.title}</DialogTitle>
        <DialogDescription className="sr-only">
          {pmsText("Review, edit and start work on this item.")}
        </DialogDescription>
        {item ? (
          <PmsItemBody key={`${item.kind}:${item.id}`} item={item} onChanged={onChanged} />
        ) : null}
      </DialogPopup>
    </Dialog>
  );
}
