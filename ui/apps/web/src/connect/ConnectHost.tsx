import { hasDesktop } from "~/env";
import { AccountDialog } from "./AccountDialog";
import { ConnectComputersCoordinator } from "./ConnectComputersCoordinator";
import { DeviceApprovalCoordinator } from "./DeviceApprovalCoordinator";
import { OnboardingDialog } from "./OnboardingDialog";
import { SignInDialog } from "./SignInDialog";

/** What the user's account and devices need on every page. */
export function ConnectHost() {
  return (
    <>
      <DeviceApprovalCoordinator />
      {hasDesktop("account") ? (
        <>
          <ConnectComputersCoordinator />
          <SignInDialog />
          <AccountDialog />
          <OnboardingDialog />
        </>
      ) : null}
    </>
  );
}
