import type { DesktopAccountDevice } from "@zerux/contracts";
import { resolveEnvironmentMachineKind } from "@zerux/contracts";
import { useGT } from "gt-react";
import type { ReactNode } from "react";

import {
  ConnectionStatusDot,
  connectionPhaseDotClassName,
  connectionPhasePingClassName,
} from "~/components/ConnectionStatusDot";
import { EnvironmentMachineIcon } from "~/components/EnvironmentMachineIcon";
import { ITEM_ROW_CLASSNAME, ITEM_ROW_INNER_CLASSNAME } from "~/components/settings/itemRows";
import { Button } from "~/components/ui/button";
import { cn } from "~/lib/utils";
import { type EnvironmentPresentation, useEnvironments } from "~/state/environments";
import { textDirection } from "~/textDirection";
import { isPhone, useAccount } from "./account";
import { useConnectAttempts, useConnectComputer } from "./computers";

/** The other computers of the account; `showAdded` also lists those this window has already. */
export function AccountComputerRows({
  showAdded = false,
  empty = null,
}: {
  readonly showAdded?: boolean;
  readonly empty?: ReactNode;
}) {
  const account = useAccount();
  const { environments } = useEnvironments();
  const saved = new Map(environments.map((one) => [one.environmentId as string, one]));
  const computers = (account?.devices ?? []).filter(
    (device) =>
      device.id !== account?.own &&
      !isPhone(device) &&
      device.url !== null &&
      (showAdded || !saved.has(device.environmentId)),
  );
  if (computers.length === 0) return empty;
  return computers.map((device) => (
    <ComputerRow
      key={device.id}
      device={device}
      environment={saved.get(device.environmentId) ?? null}
    />
  ));
}

function ComputerRow({
  device,
  environment,
}: {
  readonly device: DesktopAccountDevice;
  readonly environment: EnvironmentPresentation | null;
}) {
  const gt = useGT();
  const attempt = useConnectAttempts().get(device.id);
  const connect = useConnectComputer();
  const connecting = attempt?.phase === "connecting";
  const failed = attempt?.phase === "failed";
  const phase = connecting
    ? "connecting"
    : failed
      ? "error"
      : (environment?.connection.phase ?? (device.online ? "connected" : "offline"));
  const status = connecting
    ? attempt.code
      ? gt`Waiting for approval. ${{ environment: device.name }} shows the code ${{ code: attempt.code }}.`
      : gt`Connecting…`
    : failed
      ? attempt.problem
      : environment
        ? phase === "connected"
          ? gt`Connected`
          : gt`Added`
        : device.online
          ? gt`Not added · Online`
          : gt`Not added · Offline`;

  return (
    <div className={ITEM_ROW_CLASSNAME}>
      <div className={ITEM_ROW_INNER_CLASSNAME}>
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <ConnectionStatusDot
              dotClassName={connectionPhaseDotClassName(phase)}
              pingClassName={connectionPhasePingClassName(phase)}
              tooltipText={status}
            />
            <EnvironmentMachineIcon
              aria-hidden
              kind={resolveEnvironmentMachineKind(environment?.serverConfig ?? null)}
              className="size-4 shrink-0 text-muted-foreground"
            />
            <p className="truncate text-sm font-medium" dir={textDirection(device.name)}>
              {device.name}
            </p>
          </div>
          <p
            className={cn("mt-1 text-xs", failed ? "text-destructive" : "text-muted-foreground")}
            role={failed ? "alert" : undefined}
          >
            Zerux Connect · {status}
          </p>
        </div>
        {environment && !connecting && !failed ? (
          <Button size="sm" variant="outline" disabled>
            {phase === "connected" ? gt`Connected` : gt`Added`}
          </Button>
        ) : (
          <Button
            size="sm"
            disabled={connecting || !device.online}
            onClick={() => void connect(device, environment?.environmentId ?? null)}
          >
            {connecting
              ? gt`Adding…`
              : failed
                ? gt`Try again`
                : gt({ context: "verb, adds an environment" })`Add`}
          </Button>
        )}
      </div>
    </div>
  );
}
