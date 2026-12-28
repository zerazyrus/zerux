import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import { getPairingTokenFromUrl } from "@zerux/shared/remote";
import { getMessages, T, useGT } from "gt-react";
import { PlusIcon } from "lucide-react";
import { useState } from "react";

import { connectPairing } from "~/connection/onboarding";
import { makeVerificationCode } from "~/lib/verificationCode";
import { usePrimaryEnvironment } from "~/state/environments";
import { useAtomCommand } from "~/state/use-atom-command";
import { AnimatedHeight } from "../AnimatedHeight";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
  DialogTrigger,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { toastManager } from "../ui/toast";

function readPairingUrl(text: string): { readonly host: string; readonly code: string } | null {
  const trimmed = text.trim();
  const url = URL.canParse(trimmed) ? new URL(trimmed) : null;
  const code = url ? getPairingTokenFromUrl(url) : null;
  return url && code ? { host: url.origin, code } : null;
}

export function AddEnvironmentDialog() {
  const gt = useGT();
  const ownName = usePrimaryEnvironment()?.label;
  const connect = useAtomCommand(connectPairing, { reportFailure: false });
  const [open, setOpen] = useState(false);
  const [host, setHost] = useState("");
  const [code, setCode] = useState("");
  const [verificationCode, setVerificationCode] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const adding = verificationCode !== null;

  const add = async () => {
    const number = makeVerificationCode();
    setVerificationCode(number);
    setProblem(null);
    const result = await connect({
      host,
      pairingCode: code,
      verificationCode: number,
      ...(ownName ? { clientLabel: ownName } : {}),
    });
    setVerificationCode(null);
    if (result._tag === "Success") {
      setOpen(false);
      setHost("");
      setCode("");
      toastManager.add({
        type: "success",
        title: gt`Environment added`,
        description: gt`The environment is saved and will reconnect on app startup.`,
      });
    } else if (!isAtomCommandInterrupted(result)) {
      setProblem(atomCommandFailureMessage(result, await getMessages()));
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (adding) return;
        setProblem(null);
        setOpen(next);
      }}
    >
      <DialogTrigger
        render={
          <Button size="xs" variant="ghost-muted">
            <PlusIcon className="size-3" />
            <T>Add environment</T>
          </Button>
        }
      />
      <DialogPopup className="max-w-xl">
        <DialogHeader>
          <DialogTitle>
            <T>Add Environment</T>
          </DialogTitle>
          <DialogDescription>
            <T>
              Pair another environment to this client. On that computer, open Settings → Sharing &
              access and choose Create link.
            </T>
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <form
            className="space-y-4"
            onSubmit={(event) => {
              event.preventDefault();
              void add();
            }}
          >
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="block">
                <span className="mb-1.5 block text-xs font-medium text-foreground">
                  <T>Host</T>
                </span>
                <Input
                  autoCapitalize="none"
                  autoComplete="off"
                  autoCorrect="off"
                  autoFocus
                  disabled={adding}
                  placeholder="zerux.example.com"
                  spellCheck={false}
                  value={host}
                  onChange={(event) => {
                    const pairing = readPairingUrl(event.target.value);
                    setHost(pairing?.host ?? event.target.value);
                    if (pairing) setCode(pairing.code);
                  }}
                />
              </label>
              <label className="block">
                <span className="mb-1.5 block text-xs font-medium text-foreground">
                  <T>Pairing code</T>
                </span>
                <Input
                  autoCapitalize="characters"
                  autoComplete="off"
                  autoCorrect="off"
                  disabled={adding}
                  placeholder={gt`PAIRCODE`}
                  spellCheck={false}
                  value={code}
                  onChange={(event) => setCode(event.target.value)}
                />
              </label>
            </div>
            <span className="block text-2xs text-muted-foreground">
              <T>Paste a full pairing URL here to fill both fields automatically.</T>
            </span>
            <AnimatedHeight>
              {adding ? (
                <div className="grid justify-items-center gap-1 pb-4 text-center text-sm text-muted-foreground">
                  <T>If the other computer asks, approve there. It shows the same number:</T>
                  <span className="font-mono text-2xl font-semibold tracking-widest text-foreground">
                    {verificationCode}
                  </span>
                </div>
              ) : problem ? (
                <p className="pb-4 text-xs text-destructive" role="alert">
                  {problem}
                </p>
              ) : null}
              <Button
                type="submit"
                variant="outline"
                className="w-full"
                disabled={adding || !host.trim() || !code.trim()}
              >
                <PlusIcon className="size-3.5" />
                {adding ? gt`Adding…` : gt`Add environment`}
              </Button>
            </AnimatedHeight>
          </form>
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}
