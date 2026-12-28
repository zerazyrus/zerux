import { useAtomValue } from "@effect/atom-react";
import { hasSignedInAccount } from "@zerux/client-runtime/new-provider";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import type { ProviderDriverKind } from "@zerux/contracts/providerInstance";
import { T, Var } from "gt-react";
import { InfoIcon } from "lucide-react";
import { providersIgnoringCheckedAtAtom } from "../../state/server";
import { Alert, AlertDescription } from "../ui/alert";
import { providerClients } from "./providerDriverMeta";

/** Shown while adding a Claude or Codex account when the environment already has one signed in. */
export function MultipleAccountsNote({
  environmentId,
  driver,
}: {
  readonly environmentId: EnvironmentId;
  readonly driver: ProviderDriverKind;
}) {
  const show = useAtomValue(providersIgnoringCheckedAtAtom(environmentId), (providers) =>
    hasSignedInAccount([{ providers }], driver),
  );
  if (!show) return null;
  return (
    <Alert variant="info" role="note">
      <InfoIcon aria-hidden />
      <AlertDescription>
        <p>
          <T>
            We do not recommend managing multiple{" "}
            <Var>{providerClients.get(driver)?.label ?? driver}</Var> accounts in Zerux.
          </T>
        </p>
      </AlertDescription>
    </Alert>
  );
}
