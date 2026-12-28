import { thrownErrorMessage } from "@zerux/client-runtime/errors";
import * as Schema from "effect/Schema";
import { msg, T, useGT, useMessages } from "gt-react";
import { useState } from "react";

import { Button } from "~/components/ui/button";
import { Checkbox } from "~/components/ui/checkbox";
import { Dialog } from "~/components/ui/dialog";
import { Switch } from "~/components/ui/switch";
import { toastManager } from "~/components/ui/toast";
import {
  WizardFooter,
  WizardHeader,
  WizardPanel,
  WizardPopup,
  WizardSteps,
} from "~/components/ui/wizard";
import { useLocalStorage } from "~/hooks/useLocalStorage";
import { useUpdatePrimarySettings } from "~/hooks/useSettings";
import { usePrimaryEnvironment } from "~/state/environments";
import { AccountComputerRows } from "./AccountComputerRows";
import { publishAccount, useAccount } from "./account";

const OPT_OUT_KEY = "zerux:connect-onboarding-opt-out:v1";
const OptOut = Schema.Array(Schema.String);
const NOBODY: typeof OptOut.Type = [];

const STEPS = [msg("Publish"), msg("Connect devices")];

/** Opens after signing in: what the account is for on this computer. */
export function OnboardingDialog() {
  const gt = useGT();
  const m = useMessages();
  const account = useAccount();
  const [optedOut, setOptedOut] = useLocalStorage(OPT_OUT_KEY, NOBODY, OptOut);
  const approvalRequired =
    usePrimaryEnvironment()?.serverConfig?.settings.requireConnectDeviceApproval === true;
  const updateSettings = useUpdatePrimarySettings();
  /** Undefined at the start, so an account that is there already is not a fresh sign-in. */
  const [observed, setObserved] = useState<string | null | undefined>(undefined);
  const [openFor, setOpenFor] = useState<string | null>(null);
  const [step, setStep] = useState(0);
  const [publish, setPublish] = useState(true);
  const [requireApproval, setRequireApproval] = useState(false);
  const [dontShowAgain, setDontShowAgain] = useState(false);
  const [applying, setApplying] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  // While connecting the email is not known yet, which must not look like being signed out.
  const now =
    account?.status === "connected"
      ? account.email
      : account && account.status !== "connecting"
        ? null
        : undefined;
  if (now !== undefined && now !== observed) {
    setObserved(now);
    if (observed !== undefined && now !== null && !optedOut.includes(now)) {
      setStep(0);
      setPublish(true);
      setRequireApproval(false);
      setDontShowAgain(false);
      setProblem(null);
      setOpenFor(now);
    }
    if (now === null) setOpenFor(null);
  }

  const complete = () => {
    if (applying) return;
    if (openFor && dontShowAgain) setOptedOut((current) => [...new Set([...current, openFor])]);
    setOpenFor(null);
  };

  const apply = async () => {
    setApplying(true);
    setProblem(null);
    // Publishing waits for the save, so a failed one cannot leave the computer open unasked.
    const saved =
      !requireApproval ||
      approvalRequired ||
      (await new Promise<boolean>((resolve) =>
        updateSettings(
          { requireConnectDeviceApproval: true },
          { onSaved: () => resolve(true), onFailed: () => resolve(false) },
        ),
      ));
    if (saved && publish) {
      const refused = await window.desktopBridge!.account!.setReachable(true).then(
        (next) => {
          publishAccount(next);
          return null;
        },
        (error: unknown) => thrownErrorMessage(error, m) ?? String(error),
      );
      setProblem(refused);
      if (refused === null) {
        toastManager.add({
          type: "success",
          title: gt`Zerux Connect enabled`,
          description: gt`This environment is available to your other devices through Zerux Connect.`,
        });
        setStep(1);
      }
    } else if (saved) setStep(1);
    setApplying(false);
  };

  return (
    <Dialog open={openFor !== null} onOpenChange={(open) => (open ? undefined : complete())}>
      <WizardPopup>
        <WizardHeader
          title={gt`Set up Zerux Connect`}
          description={
            <T>
              Mesh your devices together. Publish this environment and connect the rest, all in one
              place.
            </T>
          }
        >
          <WizardSteps
            steps={STEPS.map((label) => m(label))}
            currentStep={step}
            isStepDisabled={() => applying}
            onStepChange={setStep}
          />
        </WizardHeader>
        <WizardPanel>
          {step === 0 ? (
            <div className="space-y-3">
              <div className="rounded-lg border">
                <ToggleRow
                  title={gt`Publish this environment`}
                  description={gt`Make this environment available to your other devices through Zerux Connect.`}
                  checked={publish}
                  disabled={applying}
                  onCheckedChange={setPublish}
                />
                <ToggleRow
                  title={gt`Require approval for new devices`}
                  description={gt`Devices that sign in to your Zerux Connect account wait until someone already connected here approves them.`}
                  checked={requireApproval || approvalRequired}
                  disabled={applying || approvalRequired}
                  onCheckedChange={setRequireApproval}
                />
              </div>
              {problem ? (
                <p className="text-xs text-destructive" role="alert">
                  {problem}
                </p>
              ) : null}
            </div>
          ) : (
            <div className="overflow-hidden rounded-lg border">
              <AccountComputerRows
                showAdded
                empty={
                  <p className="px-4 py-6 text-center text-sm text-muted-foreground">
                    <T>
                      No other environments are published to your account yet. Publish one from
                      another device and it will show up here.
                    </T>
                  </p>
                }
              />
            </div>
          )}
        </WizardPanel>
        <WizardFooter
          leading={
            <label className="flex cursor-pointer items-center gap-2 self-start text-xs text-muted-foreground sm:self-center">
              <Checkbox
                checked={dontShowAgain}
                onCheckedChange={(checked) => setDontShowAgain(checked === true)}
              />
              <T>Don't show this again</T>
            </label>
          }
        >
          {step === 0 ? (
            <>
              <Button variant="ghost" disabled={applying} onClick={() => setStep(1)}>
                <T>Not now</T>
              </Button>
              <Button disabled={applying} onClick={() => void apply()}>
                {applying ? gt`Enabling…` : gt`Continue`}
              </Button>
            </>
          ) : (
            <Button onClick={complete}>
              <T>Done</T>
            </Button>
          )}
        </WizardFooter>
      </WizardPopup>
    </Dialog>
  );
}

function ToggleRow({
  title,
  description,
  checked,
  disabled,
  onCheckedChange,
}: {
  readonly title: string;
  readonly description: string;
  readonly checked: boolean;
  readonly disabled: boolean;
  readonly onCheckedChange: (enabled: boolean) => void;
}) {
  return (
    <div className="flex items-start justify-between gap-4 border-t border-border/60 px-4 py-3 first:border-t-0">
      <div className="min-w-0">
        <p className="text-sm font-medium">{title}</p>
        <p className="mt-1 text-xs text-muted-foreground">{description}</p>
      </div>
      <Switch
        aria-label={title}
        checked={checked}
        disabled={disabled}
        onCheckedChange={onCheckedChange}
      />
    </div>
  );
}
