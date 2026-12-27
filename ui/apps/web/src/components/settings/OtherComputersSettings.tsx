import {
  connectionErrorText,
  type EnvironmentConnectionPhase,
} from "@zerux/client-runtime/connection";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@zerux/client-runtime/state/runtime";
import { getPairingTokenFromUrl } from "@zerux/shared/remote";
import { getMessages, msg, T, useGT, useMessages } from "gt-react";
import { useState } from "react";

import { requestConfirmDialog } from "~/confirmDialog";
import { environmentCatalog } from "~/connection/catalog";
import { connectPairing } from "~/connection/onboarding";
import { makeVerificationCode } from "~/lib/verificationCode";
import {
  type EnvironmentPresentation,
  useEnvironments,
  usePrimaryEnvironment,
} from "~/state/environments";
import { useAtomCommand } from "~/state/use-atom-command";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Switch } from "../ui/switch";
import { toastManager } from "../ui/toast";
import { useConnectionDiagnosis } from "./ConnectionDiagnosisDetails";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

const PHASE_TEXT: Readonly<Record<EnvironmentConnectionPhase, string>> = {
  available: msg("Not connected"),
  offline: msg("Offline"),
  connecting: msg("Connecting…"),
  reconnecting: msg("Connecting…"),
  connected: msg("Connected"),
  unsupported: msg("Its version of Zerux does not match this one"),
  error: msg("Not connected"),
};

/** The computers whose threads this window shows beside its own. */
export function OtherComputersSettings() {
  const gt = useGT();
  const searchableSetting = useSearchableSetting();
  const { environments } = useEnvironments();
  const others = environments.filter(
    (environment) => environment.entry.target._tag === "BearerConnectionTarget",
  );
  return (
    <SettingsSection id="other-computers" title={gt`Other computers`}>
      <SettingsRow
        {...searchableSetting("devices-other-computers")}
        description={gt`Work with the threads of another computer in this window. On that computer, turn on one of the ways below, then choose Pair a device.`}
        control={<AddComputerButton />}
      />
      {others.map((environment) => (
        <ComputerRow key={environment.environmentId} environment={environment} />
      ))}
    </SettingsSection>
  );
}

function hasCode(address: string): boolean {
  const url = URL.canParse(address.trim()) ? new URL(address.trim()) : null;
  return url !== null && getPairingTokenFromUrl(url) !== null;
}

function AddComputerButton() {
  const gt = useGT();
  const thisComputer = usePrimaryEnvironment()?.label;
  const connect = useAtomCommand(connectPairing, { reportFailure: false });
  const [open, setOpen] = useState(false);
  const [address, setAddress] = useState("");
  const [code, setCode] = useState("");
  const [verificationCode, setVerificationCode] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const connecting = verificationCode !== null;
  const wholeLink = hasCode(address);

  const add = async () => {
    const number = makeVerificationCode();
    setVerificationCode(number);
    setProblem(null);
    const result = await connect({
      ...(wholeLink ? { pairingUrl: address } : { host: address, pairingCode: code }),
      verificationCode: number,
      ...(thisComputer ? { clientLabel: thisComputer } : {}),
    });
    setVerificationCode(null);
    if (result._tag === "Success") {
      setOpen(false);
      setAddress("");
      setCode("");
    } else if (!isAtomCommandInterrupted(result)) {
      setProblem(atomCommandFailureMessage(result, await getMessages()));
    }
  };

  return (
    <>
      <Button
        size="xs"
        variant="outline"
        onClick={() => {
          setProblem(null);
          setOpen(true);
        }}
      >
        <T>Add a computer</T>
      </Button>
      <Dialog open={open} onOpenChange={(next) => (connecting ? undefined : setOpen(next))}>
        <DialogPopup className="max-w-sm">
          <form
            className="contents"
            onSubmit={(event) => {
              event.preventDefault();
              void add();
            }}
          >
            <DialogHeader>
              <DialogTitle>
                <T>Add a computer</T>
              </DialogTitle>
              <DialogDescription>
                <T>
                  Paste the link that Pair a device shows on the other computer, or type its address
                  and code.
                </T>
              </DialogDescription>
            </DialogHeader>
            <DialogPanel className="grid gap-3">
              <label className="space-y-1 text-xs text-muted-foreground">
                <T>Link or address</T>
                <Input
                  autoCapitalize="none"
                  autoComplete="off"
                  autoCorrect="off"
                  autoFocus
                  disabled={connecting}
                  placeholder="zerux.example.com"
                  spellCheck={false}
                  value={address}
                  onChange={(event) => setAddress(event.currentTarget.value)}
                />
              </label>
              {wholeLink ? null : (
                <label className="space-y-1 text-xs text-muted-foreground">
                  <T>Pairing code</T>
                  <Input
                    autoCapitalize="characters"
                    autoComplete="off"
                    autoCorrect="off"
                    className="font-mono"
                    disabled={connecting}
                    spellCheck={false}
                    value={code}
                    onChange={(event) => setCode(event.currentTarget.value)}
                  />
                </label>
              )}
              {connecting ? (
                <div className="grid justify-items-center gap-1 text-center text-sm text-muted-foreground">
                  <T>If the other computer asks, approve there. It shows the same number:</T>
                  <span className="font-mono text-2xl font-semibold tracking-widest text-foreground">
                    {verificationCode}
                  </span>
                </div>
              ) : null}
              {problem ? (
                <p className="text-sm text-destructive-foreground" role="alert">
                  {problem}
                </p>
              ) : null}
            </DialogPanel>
            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                disabled={connecting}
                onClick={() => setOpen(false)}
              >
                <T>Cancel</T>
              </Button>
              <Button
                type="submit"
                disabled={connecting || !address.trim() || (!wholeLink && !code.trim())}
              >
                {connecting ? gt`Connecting…` : gt`Add`}
              </Button>
            </DialogFooter>
          </form>
        </DialogPopup>
      </Dialog>
    </>
  );
}

function ComputerRow({ environment }: { readonly environment: EnvironmentPresentation }) {
  const gt = useGT();
  const m = useMessages();
  const { environmentId, label, connection } = environment;
  const enabled = environment.entry.enabled;
  const { diagnosis } = useConnectionDiagnosis(environment);
  const setEnabled = useAtomCommand(environmentCatalog.setEnabled, { reportFailure: false });
  const retry = useAtomCommand(environmentCatalog.retryNow, { reportFailure: false });
  const remove = useAtomCommand(environmentCatalog.remove, { reportFailure: false });
  const [busy, setBusy] = useState(false);

  const change = async (run: () => ReturnType<typeof remove>) => {
    setBusy(true);
    const result = await run();
    setBusy(false);
    if (result._tag !== "Success" && !isAtomCommandInterrupted(result))
      toastManager.add({
        type: "error",
        title: gt`Could not change ${{ computer: label }}`,
        description: atomCommandFailureMessage(result, await getMessages()),
      });
  };
  const confirmRemove = async () => {
    const confirmed = await requestConfirmDialog(
      gt`Remove ${{ computer: label }} from this computer?
Its threads stay there. To see them here again you have to pair again.`,
      { variant: "destructive" },
    );
    if (confirmed) await change(() => remove(environmentId));
  };

  const problem =
    enabled && (diagnosis?.headline ?? null) !== null
      ? diagnosis!.headline
      : enabled && connection.phase === "unsupported"
        ? connectionErrorText(connection, m)
        : null;

  return (
    <SettingsRow
      title={label}
      description={environment.displayUrl}
      status={
        problem ? (
          <span className="text-destructive-foreground" role="alert">
            {[problem, diagnosis?.steps[0]].filter(Boolean).join(". ")}
          </span>
        ) : enabled ? (
          m(PHASE_TEXT[connection.phase])
        ) : (
          gt`Turned off`
        )
      }
      control={
        <>
          {problem ? (
            <Button size="xs" variant="outline" onClick={() => void retry(environmentId)}>
              <T>Try again</T>
            </Button>
          ) : null}
          <Button
            size="xs"
            variant="destructive-outline"
            disabled={busy}
            aria-label={gt`Remove ${{ device: label }}`}
            onClick={() => void confirmRemove()}
          >
            <T>Remove</T>
          </Button>
          <Switch
            aria-label={gt`Use ${{ computer: label }}`}
            checked={enabled}
            disabled={busy}
            onCheckedChange={(next) =>
              void change(() => setEnabled({ environmentId, enabled: next }))
            }
          />
        </>
      }
    />
  );
}
