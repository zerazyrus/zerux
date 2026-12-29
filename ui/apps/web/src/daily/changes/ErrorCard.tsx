import { useGT } from "gt-react";
import { TriangleAlert, X } from "lucide-react";
import { useState } from "react";

import { Button } from "../ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../ui/overlays";
import { summarizeFailure } from "./commit-actions";

/** A command git refused, with its whole output behind Details. */
export function ErrorCard({
  id,
  title,
  output,
  onDismiss,
}: {
  id: string;
  title: string;
  output: string;
  onDismiss: () => void;
}) {
  const gt = useGT();
  const [open, setOpen] = useState(false);
  const summary = summarizeFailure(output);
  const close = gt({ context: "button, closes the dialog" })`Close`;
  return (
    <div
      id={id}
      role="alert"
      className="mt-2 min-w-0 overflow-hidden rounded-lg border border-destructive/20 bg-card text-card-foreground shadow-xs"
    >
      <div className="h-0.5 bg-destructive/70" aria-hidden="true" />
      <div className="grid min-w-0 gap-2 px-2.5 py-2.5">
        <div className="grid min-w-0 grid-cols-[1rem_minmax(0,1fr)] gap-1.5">
          <span className="mt-px inline-flex size-4 shrink-0 items-center justify-center rounded-full bg-destructive/10 text-destructive">
            <TriangleAlert className="size-3" aria-hidden="true" />
          </span>
          <div className="flex min-w-0 items-center gap-1.5">
            <span className="text-xs font-semibold text-foreground">{title}</span>
            <Button
              variant="ghost"
              size="icon-xs"
              className="-my-1 ml-auto text-muted-foreground"
              aria-label={gt`Dismiss`}
              onClick={onDismiss}
            >
              <X className="size-3.5" />
            </Button>
          </div>
          <p className="col-start-2 mt-0.5 line-clamp-3 min-w-0 font-mono text-[11px] leading-4 wrap-anywhere whitespace-pre-line text-muted-foreground">
            {summary}
          </p>
        </div>
        {output.trim() !== summary ? (
          <div className="ml-[1.375rem] flex min-w-0 flex-wrap items-center gap-1.5">
            <Button variant="outline" size="xs" onClick={() => setOpen(true)}>
              {gt`Details`}
            </Button>
          </div>
        ) : null}
      </div>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="flex max-h-[85vh] min-h-0 flex-col sm:max-w-2xl">
          <DialogHeader className="shrink-0">
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>
              <span className="line-clamp-2 wrap-anywhere whitespace-pre-line">{summary}</span>
            </DialogDescription>
          </DialogHeader>
          <pre className="max-h-[60vh] min-h-0 overflow-auto rounded-md border border-border bg-muted/40 p-3 font-mono text-xs wrap-anywhere whitespace-pre-wrap text-foreground">
            {output}
          </pre>
          <DialogFooter className="shrink-0">
            <Button variant="outline" size="sm" onClick={() => setOpen(false)}>
              {close}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
