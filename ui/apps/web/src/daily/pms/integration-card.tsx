import { LoaderCircle } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "~/lib/utils";

/** An outside service in Settings: what it is, whether it is connected, and its own settings. */
export function IntegrationCard(props: {
  id: string;
  icon: ReactNode;
  name: string;
  description: ReactNode;
  statusLabel: string;
  statusTone: "connected" | "attention";
  checking: boolean;
  actions?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <section
      id={props.id}
      tabIndex={-1}
      className="rounded-lg border border-border bg-card p-4 text-card-foreground"
    >
      <div className="flex flex-wrap items-start gap-3">
        <span className="shrink-0 text-muted-foreground">{props.icon}</span>
        <div className="min-w-0 flex-1 basis-[16rem] space-y-0.5">
          <p className="text-sm font-medium">{props.name}</p>
          <p className="text-xs text-muted-foreground">{props.description}</p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center gap-1.5">
          {props.actions}
          {props.checking ? (
            <LoaderCircle className="size-4 shrink-0 animate-spin text-muted-foreground" />
          ) : (
            <span
              className={cn(
                "shrink-0 rounded-full border px-2.5 py-1 text-[11px] font-medium",
                props.statusTone === "connected"
                  ? "border-status-success-border bg-status-success-background text-status-success"
                  : "border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-300",
              )}
            >
              {props.statusLabel}
            </span>
          )}
        </div>
      </div>
      {props.children}
    </section>
  );
}

export function IntegrationDetails({ children }: { children: ReactNode }) {
  return <div className="mt-4 space-y-2 border-t border-border/60 pt-4">{children}</div>;
}
