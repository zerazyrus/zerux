import type { DailyPanelProps } from "../panel";
import { PmsItemBody } from "./pms-item-drawer";
import { usePmsThreadLink } from "./pms-task-links";
import { translate } from "./pms-i18n";

/** The ticket or task the thread was started from. */
export function TaskPanel({ threadRef }: DailyPanelProps) {
  const item = usePmsThreadLink(threadRef);
  if (item === null) {
    return (
      <p className="flex h-full items-center justify-center p-6 text-center text-sm text-muted-foreground">
        {translate("noThreadItem", "This thread was not started from a ticket or task.")}
      </p>
    );
  }
  return <PmsItemBody key={`${item.kind}:${item.id}`} item={item} onChanged={() => {}} />;
}
