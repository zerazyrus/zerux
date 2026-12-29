import { useGT } from "gt-react";
import { useState } from "react";

import { Button } from "../ui/button";
import { Input, Label } from "../ui/field";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../ui/overlays";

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
      <DialogContent className="sm:max-w-sm" showCloseButton={false}>
        <DialogHeader>
          <DialogTitle className="text-base">{gt`Sudo password for ${{ account }}`}</DialogTitle>
          <DialogDescription className="text-xs">
            {gt`Kept only until Zerux quits; never saved to disk.`}
          </DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (password) onDone(password);
          }}
        >
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="sftp-sudo-password">{gt`Password`}</Label>
            <Input
              id="sftp-sudo-password"
              type="password"
              autoComplete="off"
              autoFocus
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
            {wrong && <p className="text-xs text-destructive">{gt`Wrong password, try again.`}</p>}
          </div>
          <DialogFooter>
            <Button type="button" variant="outline" size="sm" onClick={() => onDone(null)}>
              {gt`Cancel`}
            </Button>
            <Button type="submit" size="sm" disabled={!password}>
              {gt({ context: "verb, sends files to the server" })`Upload`}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
