import type { DailyPanelProps } from "../panel";
import { PmsItemBody } from "./pms-item-body";
import { usePmsThreadLink } from "./pms-task-links";
import { pmsText } from "./pms-text";

/** The ticket or task the thread was started from. */
export function TaskPanel({ threadRef }: DailyPanelProps) {
  const item = usePmsThreadLink(threadRef);
  if (item === null) {
    return (
      <p className="flex h-full items-center justify-center p-6 text-center text-sm text-muted-foreground">
        {pmsText("This thread was not started from a ticket or task.")}
      </p>
    );
  }
  return <PmsItemBody key={`${item.kind}:${item.id}`} item={item} onChanged={() => {}} />;
}
