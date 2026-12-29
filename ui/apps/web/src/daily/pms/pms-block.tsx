import { ChevronDownIcon } from "lucide-react";
import type { ReactNode } from "react";

import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "~/components/ui/collapsible";
import { cn } from "~/lib/utils";
import { pmsText } from "./pms-text";
import type { PmsDetailSectionKey } from "./pms-types";

export function pmsSectionTitle(key: PmsDetailSectionKey): string {
  switch (key) {
    case "description":
      return pmsText("Description");
    case "steps":
      return pmsText("Steps to reproduce");
    case "expected":
      return pmsText("Expected result");
    case "actual":
      return pmsText("Actual result");
    case "solution":
      return pmsText("Solution");
  }
}

/** One titled group of a ticket or task, framed so its fields read as one block. */
export function PmsBlock({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Collapsible
      defaultOpen
      render={<section />}
      className="overflow-hidden rounded-xl border border-border/60 bg-card/40"
    >
      <CollapsibleTrigger className="group flex w-full items-center justify-between gap-2 px-4 py-2.5 text-start text-sm font-medium text-foreground outline-none hover:bg-muted/20 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset">
        {title}
        <ChevronDownIcon
          aria-hidden
          className="size-3.5 shrink-0 text-muted-foreground transition-transform group-data-panel-open:rotate-180"
        />
      </CollapsibleTrigger>
      <CollapsiblePanel>
        <div className="border-t border-border/50 p-4">{children}</div>
      </CollapsiblePanel>
    </Collapsible>
  );
}

/** `as="div"` when the content is not one input: a label would pass its clicks to the first button. */
export function PmsField({
  label,
  as: Tag = "label",
  className,
  children,
}: {
  label: string;
  as?: "label" | "div";
  className?: string;
  children: ReactNode;
}) {
  return (
    <Tag className={cn("flex min-w-0 flex-col gap-1.5", className)}>
      <span className="text-xs font-medium text-muted-foreground">{label}</span>
      {children}
    </Tag>
  );
}

/** A value PMS does not let this form change: boxed like an input, but filled in grey. */
export function PmsReadOnly({ value }: { value: string | null }) {
  return (
    <div className="min-h-7 rounded-lg border border-border/60 bg-muted px-2.5 py-1 text-sm leading-relaxed break-words whitespace-pre-wrap text-foreground select-text">
      {value || <span className="text-muted-foreground">—</span>}
    </div>
  );
}
