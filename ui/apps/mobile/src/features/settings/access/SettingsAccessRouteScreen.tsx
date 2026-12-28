import { useNavigation } from "@react-navigation/native";
import {
  type AccessComputer,
  buildClientRows,
  canRevoke,
  type ClientRow,
  isLive,
  isOfAccount,
  placeState,
} from "@zerux/client-runtime/access-clients";
import type { AuthClientMetadata } from "@zerux/contracts/auth";
import { type M, useGT, useMessages } from "gt-react-native";
import { useState } from "react";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import type { AppSymbolName } from "../../../components/ui/AppSymbol";
import * as Dialog from "../../../components/ui/Dialog";
import { EmptyState } from "../../../components/ui/EmptyState";
import { ListActionRow } from "../../../components/ui/ListActionRow";
import { ListRow } from "../../../components/ui/ListRow";
import { ScreenScrollView } from "../../../components/ui/ScreenScrollView";
import { appAtomRegistry } from "../../../state/atom-registry";
import { authEnvironment } from "../../../state/auth";
import { useAtomCommand } from "../../../state/use-atom-command";
import { accountRecordAtom, useAccount } from "../../account/account";
import { useVisibleSecondClock } from "../../threads/use-visible-second-clock";
import { SettingsScreen } from "../components/SettingsScreen";
import { SettingsSection } from "../components/SettingsSection";
import { SettingsSwitchRow } from "../components/SettingsSwitchRow";
import { useSettingsWriter } from "../useSettingsWriter";
import {
  createdPairingCodesAtom,
  reportAccessFailure,
  useAccessComputers,
} from "./accessComputers";
import { useAtomValue } from "@effect/atom-react";
import { formatTimeLeft } from "./timeLeft";

const CLIENT_SYMBOLS: Record<AuthClientMetadata["deviceType"], AppSymbolName> = {
  desktop: "desktopcomputer",
  mobile: "iphone",
  tablet: "ipad",
  bot: "robot",
  unknown: "globe",
};

/** Every device and link that opens a connected environment. */
export function SettingsAccessRouteScreen() {
  const gt = useGT();
  const m = useMessages();
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const computers = useAccessComputers();
  const rows = buildClientRows(computers, m);
  const nowMs = useVisibleSecondClock(rows.some((row) => row.kind === "link"));
  const open = (clientKey: string) => navigation.navigate("SettingsAccessClient", { clientKey });
  const { create, creating } = useCreateLink(open);

  const groups = [
    { title: gt`Waiting for approval`, rows: rows.filter(({ kind }) => kind === "request") },
    {
      title: gt`Devices`,
      rows: rows.filter(({ kind }) => kind === "self" || kind === "device"),
    },
    { title: gt`Other clients`, rows: rows.filter(({ kind }) => kind === "session") },
    { title: gt`Pairing links`, rows: rows.filter(({ kind }) => kind === "link") },
  ].filter((group) => group.rows.length > 0);

  const askForLink = () => {
    if (computers.length === 1) return create(computers[0]!);
    void Dialog.choose(
      gt`Create a pairing link for`,
      computers.map((computer) => ({ text: computer.label, onPress: () => create(computer) })),
    );
  };

  return (
    <SettingsScreen title={gt`Sharing & access`}>
      <ScreenScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        {computers.length === 0 ? (
          <EmptyState
            variant="plain"
            title={gt`No environment connected`}
            detail={gt`Connect an environment to see who can use it.`}
          />
        ) : (
          <>
            {groups.map((group) => (
              <SettingsSection key={group.title} title={group.title} separated>
                {group.rows.map((row) => (
                  <ListRow
                    key={row.key}
                    icon={row.kind === "link" ? "link" : CLIENT_SYMBOLS[row.deviceType]}
                    label={row.name}
                    description={describeRow(row, computers.length > 1, nowMs, gt, m)}
                    onPress={() => open(row.key)}
                  />
                ))}
              </SettingsSection>
            ))}
            <SettingsSection
              footer={gt`A link lets one device in, once. It can do everything you can do here, terminals included.`}
            >
              <ListActionRow
                icon="plus"
                label={gt`Create pairing link`}
                loading={creating}
                onPress={askForLink}
              />
            </SettingsSection>
            <ApprovalSection computers={computers} />
            <SignOutOthers rows={rows} computers={computers} />
          </>
        )}
      </ScreenScrollView>
    </SettingsScreen>
  );
}

function describeRow(
  row: ClientRow,
  several: boolean,
  nowMs: number,
  gt: ReturnType<typeof useGT>,
  m: M,
): string {
  const place = row.places.find(isLive) ?? row.places[0]!;
  const where = several ? row.places.map(({ computer }) => computer.label).join(", ") : null;
  const state =
    row.kind === "self"
      ? gt`This device`
      : row.kind === "request"
        ? gt`Wants access`
        : row.link
          ? formatTimeLeft(row.link.expiresAt.epochMilliseconds - nowMs, gt)
          : isLive(place)
            ? gt({ context: "connection status" })`Connected`
            : placeState(place, nowMs, m);
  return [state, where].filter(Boolean).join(" · ");
}

function useCreateLink(onCreated: (clientKey: string) => void) {
  const gt = useGT();
  const createCredential = useAtomCommand(authEnvironment.createPairingCredential, {
    reportFailure: false,
  });
  const [creating, setCreating] = useState(false);
  const submit = async (computer: AccessComputer, label: string) => {
    setCreating(true);
    const result = await createCredential({
      environmentId: computer.environmentId,
      input: label ? { label } : {},
    });
    setCreating(false);
    if (result._tag === "Success") {
      const { credential, id } = result.value;
      appAtomRegistry.update(createdPairingCodesAtom, (codes) =>
        new Map(codes).set(id, credential),
      );
      onCreated(`link:${id}`);
    }
    await reportAccessFailure(gt`Could not create pairing URL`, result);
  };
  const create = (computer: AccessComputer) =>
    void Dialog.prompt({
      title: gt`Create pairing link`,
      message: gt`Client label (optional)`,
      initialValue: "",
      confirmText: gt`Create link`,
      onConfirm: (value) => void submit(computer, value.trim()),
    });
  return { create, creating };
}

/** Only environments of the account can meet a device that signs in by itself. */
function ApprovalSection({ computers }: { readonly computers: ReadonlyArray<AccessComputer> }) {
  const gt = useGT();
  const { devices } = useAccount();
  const { added } = useAtomValue(accountRecordAtom);
  const write = useSettingsWriter();
  const ofAccount = computers.filter(
    ({ approvalRequired, environmentId }) =>
      approvalRequired ||
      added.includes(environmentId) ||
      devices?.some((device) => device.environmentId === environmentId),
  );
  if (ofAccount.length === 0) return null;
  return (
    <SettingsSection
      title={gt`Require approval for new Zerux Connect devices`}
      footer={gt`Devices that sign in to your Zerux Connect account wait until someone already connected here approves them.`}
      separated
    >
      {ofAccount.map(({ approvalRequired, environmentId, label }) => (
        <SettingsSwitchRow
          key={environmentId}
          label={label}
          value={approvalRequired}
          onValueChange={(enabled) =>
            void write([], [{ environmentId, patch: { requireConnectDeviceApproval: enabled } }])
          }
        />
      ))}
    </SettingsSection>
  );
}

function SignOutOthers(props: {
  readonly rows: ReadonlyArray<ClientRow>;
  readonly computers: ReadonlyArray<AccessComputer>;
}) {
  const gt = useGT();
  const revokeOthers = useAtomCommand(authEnvironment.revokeOtherClients, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  const revocable = props.rows
    .filter((row) => row.kind === "device" || row.kind === "session")
    .flatMap((row) => row.places.filter(canRevoke));
  const targets = props.computers.filter((computer) =>
    revocable.some((place) => place.computer === computer),
  );
  if (targets.length === 0) return null;
  const comesBack = revocable.some(
    (place) => isOfAccount(place) && !place.computer.approvalRequired,
  );

  const revoke = async () => {
    setBusy(true);
    for (const { environmentId } of targets) {
      const result = await revokeOthers({ environmentId, input: null });
      await reportAccessFailure(gt`Could not revoke other clients`, result);
    }
    setBusy(false);
  };

  return (
    <SettingsSection>
      <ListActionRow
        icon="xmark.circle"
        tone="danger"
        label={gt`Sign out all other clients`}
        loading={busy}
        onPress={() =>
          void Dialog.confirm({
            title: gt`Sign out all other clients?`,
            message: [
              gt`Every device but this one is signed out of ${{ computers: targets.map((one) => one.label).join(", ") }}, and open pairing links stop working.`,
              ...(comesBack
                ? [
                    gt`Approval for new devices is off, so a revoked device signed in to your Zerux Connect account can connect again on its own.`,
                  ]
                : []),
            ].join("\n\n"),
            confirmText: gt`Sign out`,
            destructive: true,
            onConfirm: () => void revoke(),
          })
        }
      />
    </SettingsSection>
  );
}
