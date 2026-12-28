import { useGT } from "gt-react-native";
import { View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { ListSection } from "../../components/ui/ListSection";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { useAccount, type AccountDevice } from "./account";
import { connectComputer, isPhone, useConnectAttempts, type ConnectAttempt } from "./computers";

/** The computers of the account, with the way to add those that are not on this phone. */
export function AccountComputers() {
  const gt = useGT();
  const account = useAccount();
  const attempts = useConnectAttempts();
  const environments = useWorkspaceEnvironments();
  if (!account.isSignedIn) return null;
  const computers = account.devices?.filter((one) => one.id !== account.own && !isPhone(one));
  return (
    <ListSection
      title={gt`Computers of your account`}
      separated
      footer={
        computers?.length === 0
          ? gt`Sign in to Zerux on a computer with the same account to see it here.`
          : undefined
      }
    >
      {computers === undefined ? (
        <View className="items-center p-4">
          <AppActivityIndicator />
        </View>
      ) : computers.length === 0 ? (
        <Text className="p-4 text-base text-foreground-muted">{gt`No computers yet`}</Text>
      ) : (
        computers.map((device) => {
          const environment = environments.find(
            (one) => one.environmentId === device.environmentId,
          );
          return (
            <ComputerRow
              key={device.id}
              device={device}
              connected={environment?.connectionState === "connected"}
              attempt={attempts.get(device.id)}
              onConnect={
                environment === undefined || environment.connectionState === "error"
                  ? () => void connectComputer(device, environment?.environmentId ?? null)
                  : undefined
              }
            />
          );
        })
      )}
    </ListSection>
  );
}

function ComputerRow(props: {
  readonly device: AccountDevice;
  readonly connected: boolean;
  readonly attempt: ConnectAttempt | undefined;
  readonly onConnect: (() => void) | undefined;
}) {
  const gt = useGT();
  const { attempt, device } = props;
  const connecting = attempt?.phase === "connecting";
  const status = props.connected
    ? gt({ context: "connection status" })`Connected`
    : connecting
      ? attempt.code
        ? gt`Approve ${{ code: attempt.code }} on that computer`
        : gt({ context: "connection status" })`Connecting`
      : !device.online
        ? gt`Offline`
        : !device.url
          ? gt`Does not let other devices use it`
          : attempt?.phase === "failed"
            ? (attempt.problem ?? gt`Could not connect`)
            : gt`Online`;
  return (
    <View className="min-h-[60px] flex-row items-center gap-3 px-4 py-3">
      <View className="min-w-0 flex-1 gap-0.5">
        <Text className="text-base" numberOfLines={1}>
          {device.name}
        </Text>
        <Text className="text-sm text-foreground-muted">{status}</Text>
      </View>
      {props.onConnect && device.online && device.url ? (
        <Button
          size="compact"
          label={gt({ context: "button: connect to this computer" })`Connect`}
          loading={connecting}
          onPress={props.onConnect}
        />
      ) : null}
    </View>
  );
}
