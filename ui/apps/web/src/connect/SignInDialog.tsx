import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import { T, useGT, useMessages } from "gt-react";
import { useState } from "react";

import { Button, InlineButton } from "~/components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "~/components/ui/dialog";
import { Input } from "~/components/ui/input";
import { Spinner } from "~/components/ui/spinner";
import { isSignedIn, publishAccount, useAccount } from "./account";
import { closeConnectDialog, useConnectDialog } from "./connectDialogs";

const GUIDE_URL = "https://github.com/zerazyrus/zerux/blob/main/docs/account-server.md";

function GoogleIcon() {
  return (
    <svg aria-hidden viewBox="0 0 24 24" className="size-4">
      <path
        fill="#4285F4"
        d="M23.5 12.3c0-.8-.1-1.6-.2-2.3H12v4.5h6.5a5.5 5.5 0 0 1-2.4 3.6v3h3.9c2.2-2.1 3.5-5.2 3.5-8.8Z"
      />
      <path
        fill="#34A853"
        d="M12 24c3.2 0 6-1.1 8-2.9l-3.9-3a7.2 7.2 0 0 1-10.8-3.8h-4v3.1A12 12 0 0 0 12 24Z"
      />
      <path fill="#FBBC05" d="M5.3 14.3a7.2 7.2 0 0 1 0-4.6V6.6h-4a12 12 0 0 0 0 10.8l4-3.1Z" />
      <path
        fill="#EA4335"
        d="M12 4.8c1.8 0 3.3.6 4.6 1.8l3.4-3.4A12 12 0 0 0 1.3 6.6l4 3.1A7.2 7.2 0 0 1 12 4.8Z"
      />
    </svg>
  );
}

export function SignInDialog() {
  const gt = useGT();
  const m = useMessages();
  const account = useAccount();
  const open = useConnectDialog()?.kind === "sign-in";
  const [typed, setTyped] = useState<string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);

  if (open && isSignedIn(account)) closeConnectDialog();

  const known = account?.server.replace(/^https:\/\/|\/$/g, "") ?? "";
  const server = typed ?? known;
  const asksAddress = typed !== null || known === "";
  const signingIn = account?.status === "signing-in";
  const problem = refused ?? account?.problem ?? null;

  const signIn = () => {
    setRefused(null);
    window.desktopBridge?.account?.signIn(server).then(publishAccount, (error: unknown) => {
      setRefused(thrownErrorMessage(error, m) ?? String(error));
    });
  };
  const cancel = () => void window.desktopBridge?.account?.cancelSignIn().then(publishAccount);

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (next) return;
        if (signingIn) cancel();
        setTyped(null);
        setRefused(null);
        closeConnectDialog();
      }}
    >
      <DialogPopup className="max-w-sm">
        <form
          className="contents"
          onSubmit={(event) => {
            event.preventDefault();
            if (!signingIn && server.trim()) signIn();
          }}
        >
          <DialogHeader>
            <DialogTitle>
              <T>Sign in to Zerux Connect</T>
            </DialogTitle>
            <DialogDescription>
              <T>Use your computers from each other and from your phone.</T>
            </DialogDescription>
          </DialogHeader>
          <DialogPanel className="grid gap-4">
            {signingIn ? (
              <>
                <p
                  role="status"
                  className="flex items-center justify-center gap-2 py-2 text-sm text-muted-foreground"
                >
                  <Spinner size="sm" />
                  <T>Finish signing in in your browser</T>
                </p>
                <Button type="button" variant="outline" className="w-full" onClick={cancel}>
                  <T>Cancel</T>
                </Button>
              </>
            ) : (
              <Button
                type="submit"
                variant="outline"
                className="w-full"
                disabled={account === null || !server.trim()}
              >
                <GoogleIcon />
                <T>Continue with Google</T>
              </Button>
            )}
            {problem && !signingIn ? (
              <p className="text-xs text-destructive-foreground" role="alert">
                {problem}
              </p>
            ) : null}
            {signingIn ? null : asksAddress ? (
              <label className="block space-y-1.5 text-xs font-medium">
                <T>Account server</T>
                <Input
                  autoCapitalize="none"
                  autoComplete="off"
                  autoCorrect="off"
                  placeholder="connect.example.com"
                  spellCheck={false}
                  value={server}
                  onChange={(event) => setTyped(event.currentTarget.value)}
                />
                <a
                  className="inline-block font-normal text-muted-foreground underline"
                  href={GUIDE_URL}
                  rel="noreferrer"
                  target="_blank"
                >
                  <T>How to set up an account server</T>
                </a>
              </label>
            ) : (
              <p className="flex min-w-0 items-center justify-center gap-1.5 text-xs text-muted-foreground">
                <span className="truncate">{gt`Account server: ${{ server }}`}</span>
                <InlineButton onClick={() => setTyped(known)}>
                  <T>Change</T>
                </InlineButton>
              </p>
            )}
          </DialogPanel>
        </form>
      </DialogPopup>
    </Dialog>
  );
}
