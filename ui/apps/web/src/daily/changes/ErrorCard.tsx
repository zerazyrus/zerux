import { useGT } from "gt-react";
import { TriangleAlert, X } from "lucide-react";
import { useState } from "react";

import { Alert, AlertAction, AlertDescription, AlertTitle } from "~/components/ui/alert";
import { Button } from "~/components/ui/button";
import {
  Dialog,
  DialogPopup,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "~/components/ui/dialog";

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
    <>
      <Alert id={id} variant="error" size="compact" controlAlignment="first-line">
        <TriangleAlert aria-hidden="true" />
        <AlertTitle>{title}</AlertTitle>
        <AlertDescription>
          <p className="line-clamp-3 wrap-anywhere whitespace-pre-line">{summary}</p>
          {output.trim() !== summary ? (
            <div>
              <Button variant="outline" size="xs" onClick={() => setOpen(true)}>
                {gt`Details`}
              </Button>
            </div>
          ) : null}
        </AlertDescription>
        <AlertAction>
          <Button variant="ghost-muted" size="icon-xs" aria-label={gt`Dismiss`} onClick={onDismiss}>
            <X />
          </Button>
        </AlertAction>
      </Alert>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogPopup className="max-w-2xl">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>
              <span className="line-clamp-2 wrap-anywhere whitespace-pre-line">{summary}</span>
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <pre className="font-mono text-xs wrap-anywhere whitespace-pre-wrap text-foreground">
              {output}
            </pre>
          </DialogPanel>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              {close}
            </Button>
          </DialogFooter>
        </DialogPopup>
      </Dialog>
    </>
  );
}
