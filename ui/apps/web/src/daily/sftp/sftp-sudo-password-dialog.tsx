import { useGT } from "gt-react";
import { useState } from "react";

import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Label } from "~/components/ui/label";
import {
  Dialog,
  DialogPopup,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
} from "~/components/ui/dialog";

export function SftpSudoPasswordDialog({
  account,
  wrong,
  onDone,
}: {
  account: string;
  wrong: boolean;
  onDone: (password: string | null) => void;
}) {
  const gt = useGT();
  const [password, setPassword] = useState("");
  return (
    <Dialog defaultOpen onOpenChange={(open) => !open && onDone(null)}>
      <DialogPopup className="max-w-sm">
        <DialogHeader>
          <DialogTitle>{gt`Sudo password for ${{ account }}`}</DialogTitle>
          <DialogDescription>
            {gt`Kept only until Zerux quits; never saved to disk.`}
          </DialogDescription>
        </DialogHeader>
        <form
          className="contents"
          onSubmit={(event) => {
            event.preventDefault();
            if (password) onDone(password);
          }}
        >
          <DialogPanel className="flex flex-col gap-1.5 space-y-0">
            <Label htmlFor="sftp-sudo-password">{gt`Password`}</Label>
            <Input
              id="sftp-sudo-password"
              type="password"
              autoComplete="off"
              autoFocus
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
            {wrong && (
              <p className="text-xs text-destructive-foreground">{gt`Wrong password, try again.`}</p>
            )}
          </DialogPanel>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onDone(null)}>
              {gt`Cancel`}
            </Button>
            <Button type="submit" disabled={!password}>
              {gt({ context: "verb, sends files to the server" })`Upload`}
            </Button>
          </DialogFooter>
        </form>
      </DialogPopup>
    </Dialog>
  );
}
