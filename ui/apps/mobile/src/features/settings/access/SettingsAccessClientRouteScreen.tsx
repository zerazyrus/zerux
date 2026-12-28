import { useAtomValue } from "@effect/atom-react";
import { type StaticScreenProps, useNavigation } from "@react-navigation/native";
import {
  buildClientRows,
  canRevoke,
  type ClientPlace,
  type ClientRow,
  isOfAccount,
  placeState,
  runsOn,
} from "@zerux/client-runtime/access-clients";
import { describeDevice } from "@zerux/client-runtime/account-devices";
import { qrCodePath } from "@zerux/client-runtime/qr-code-path";
import { formatRelativeTimeLabel } from "@zerux/client-runtime/relative-time";
import * as DateTime from "effect/DateTime";
import { useGT, useMessages } from "gt-react-native";
import { useState } from "react";
import { Pressable, Share, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Path } from "react-native-svg";

import { AppText as Text } from "../../../components/ui/AppText";
import { Button } from "../../../components/ui/Button";
import * as Dialog from "../../../components/ui/Dialog";
import { EmptyState } from "../../../components/ui/EmptyState";
import { ListActionRow } from "../../../components/ui/ListActionRow";
import { ScreenScrollView } from "../../../components/ui/ScreenScrollView";
import { copyTextWithHaptic } from "../../../lib/copyTextWithHaptic";
import { authEnvironment } from "../../../state/auth";
import { useAtomCommand } from "../../../state/use-atom-command";
import { useVisibleSecondClock } from "../../threads/use-visible-second-clock";
import { SettingsScreen } from "../components/SettingsScreen";
import { SettingsSection } from "../components/SettingsSection";
import { useSettingsWriter } from "../useSettingsWriter";
import {
  createdPairingCodesAtom,
  reportAccessFailure,
  useAccessComputers,
} from "./accessComputers";
import { formatTimeLeft } from "./timeLeft";

/** One client, request or pairing link, and what each environment says about it. */
export function SettingsAccessClientRouteScreen({
  route,
}: StaticScreenProps<{ readonly clientKey: string }>) {
  const gt = useGT();
  const m = useMessages();
  const insets = useSafeAreaInsets();
  const row = buildClientRows(useAccessComputers(), m).find(
    ({ key }) => key === route.params.clientKey,
  );
  return (
    <SettingsScreen title={row?.name ?? gt({ context: "a device or browser" })`Client`}>
      <ScreenScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        {row === undefined ? (
          <EmptyState
            variant="plain"
            title={gt`No longer here`}
            detail={gt`It was used, revoked or has expired.`}
          />
        ) : row.kind === "request" ? (
          <WaitingDevice row={row} />
        ) : row.link ? (
          <PairingLink row={row} />
        ) : (
          row.places.map((place) => (
            <PlaceSection key={place.computer.environmentId} row={row} place={place} />
          ))
        )}
      </ScreenScrollView>
    </SettingsScreen>
  );
}

function Fact(props: { readonly label: string; readonly value: string }) {
  return (
    <View
      accessible
      accessibilityLabel={`${props.label}, ${props.value}`}
      className="min-h-14 flex-row items-center justify-between gap-4 px-4 py-3"
    >
      <Text className="text-base text-foreground">{props.label}</Text>
      <Text selectable className="min-w-0 shrink text-right text-base text-foreground-muted">
        {props.value}
      </Text>
    </View>
  );
}

function WaitingDevice({ row }: { readonly row: ClientRow }) {
  const gt = useGT();
  const m = useMessages();
  const navigation = useNavigation();
  const approve = useAtomCommand(authEnvironment.approveDevice, { reportFailure: false });
  const deny = useAtomCommand(authEnvironment.revokePairingLink, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  const { environmentId, label } = row.places[0]!.computer;
  const link = row.link!;
  const request = link.connectDeviceRequest!;

  const answer = async (allow: boolean) => {
    setBusy(true);
    const done = allow
      ? await reportAccessFailure(
          gt`Could not approve the device`,
          await approve({ environmentId, input: { pairingLinkId: link.id } }),
        )
      : await reportAccessFailure(
          gt`Could not deny the device`,
          await deny({ environmentId, input: { id: link.id } }),
        );
    setBusy(false);
    if (done && navigation.isFocused()) navigation.goBack();
  };

  return (
    <>
      <View className="items-center gap-2 px-4">
        <Text selectable className="font-mono text-3xl tracking-widest text-foreground">
          {request.verificationCode}
        </Text>
        <Text className="text-center text-base text-foreground-muted">
          {gt`Approve only if the device in front of you shows this code.`}
        </Text>
      </View>
      <SettingsSection separated>
        <Fact label={gt`Environment`} value={label} />
        <Fact label={gt`Device`} value={describeDevice(request.client, m)} />
      </SettingsSection>
      <View className="flex-row gap-3">
        <View className="flex-1">
          <Button
            fullWidth
            tone="danger"
            label={gt`Deny`}
            disabled={busy}
            onPress={() => void answer(false)}
          />
        </View>
        <View className="flex-1">
          <Button
            fullWidth
            tone="primary"
            label={gt`Approve`}
            loading={busy}
            onPress={() => void answer(true)}
          />
        </View>
      </View>
    </>
  );
}

function PairingLink({ row }: { readonly row: ClientRow }) {
  const gt = useGT();
  const navigation = useNavigation();
  const nowMs = useVisibleSecondClock(true);
  const revoke = useAtomCommand(authEnvironment.revokePairingLink, { reportFailure: false });
  const [revoking, setRevoking] = useState(false);
  const link = row.link!;
  const { address, environmentId, label } = row.places[0]!.computer;
  const code = useAtomValue(createdPairingCodesAtom).get(link.id) ?? null;
  const url = code && address ? `${address.replace(/\/$/, "")}/pair#token=${code}` : null;

  const remove = async () => {
    setRevoking(true);
    const done = await reportAccessFailure(
      gt`Could not revoke pairing link`,
      await revoke({ environmentId, input: { id: link.id } }),
    );
    setRevoking(false);
    if (done && navigation.isFocused()) navigation.goBack();
  };

  return (
    <>
      {url === null || code === null ? null : (
        <View className="items-center gap-3">
          <PairingQrCode url={url} />
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt`Copy code`}
            accessibilityValue={{ text: code }}
            hitSlop={8}
            onPress={() => copyTextWithHaptic(code, { target: "pairing code" })}
            className="active:opacity-60"
          >
            <Text
              numberOfLines={1}
              adjustsFontSizeToFit
              className="text-center font-mono text-2xl tracking-widest text-foreground"
            >
              {code}
            </Text>
          </Pressable>
        </View>
      )}
      <SettingsSection
        separated
        footer={
          code === null
            ? gt`The code is only shown on the device that made it.`
            : gt`Works once, for one device.`
        }
      >
        <Fact label={gt`Environment`} value={label} />
        {url === null ? null : <Fact label={gt`Address`} value={address!} />}
        <Fact
          label={gt`Status`}
          value={formatTimeLeft(link.expiresAt.epochMilliseconds - nowMs, gt)}
        />
      </SettingsSection>
      <SettingsSection separated>
        {url === null ? null : (
          <ListActionRow
            icon="doc.on.doc"
            label={gt`Copy link`}
            onPress={() => copyTextWithHaptic(url, { target: "pairing link" })}
          />
        )}
        {url === null ? null : (
          <ListActionRow
            icon="square.and.arrow.up"
            label={gt({ context: "verb, opens the system share sheet" })`Share link`}
            onPress={() => {
              // The rejection is dropped: it could repeat the link.
              Share.share({ url }).catch(() => undefined);
            }}
          />
        )}
        <ListActionRow
          icon="xmark.circle"
          tone="danger"
          label={gt`Revoke link`}
          loading={revoking}
          onPress={() => void remove()}
        />
      </SettingsSection>
    </>
  );
}

function PairingQrCode({ url }: { readonly url: string }) {
  const gt = useGT();
  const { path, size } = qrCodePath(url, "M", 2);
  return (
    <View
      accessible
      accessibilityRole="image"
      accessibilityLabel={gt`Pairing link. Scan to open on another device`}
      className="overflow-hidden rounded-2xl bg-white p-2"
    >
      <Svg width={232} height={232} viewBox={`0 0 ${size} ${size}`}>
        <Path d={path} fill="#000" />
      </Svg>
    </View>
  );
}

function PlaceSection({ row, place }: { readonly row: ClientRow; readonly place: ClientPlace }) {
  const gt = useGT();
  const m = useMessages();
  const nowMs = useVisibleSecondClock(false);
  const revokeClient = useAtomCommand(authEnvironment.revokeClient, { reportFailure: false });
  const revokeDevice = useAtomCommand(authEnvironment.revokeConnectDevice, {
    reportFailure: false,
  });
  const write = useSettingsWriter();
  const navigation = useNavigation();
  const [busy, setBusy] = useState(false);
  const { computer, device, session } = place;
  const { environmentId, label } = computer;
  const client = session?.client ?? device?.client;
  const since = device?.approvedAt ?? session?.issuedAt;
  const system = client ? runsOn(client) : "";
  const ofAccount = isOfAccount(place);
  const comesBack = ofAccount && !computer.approvalRequired;

  const revoke = async (requireApproval: boolean) => {
    setBusy(true);
    if (
      requireApproval &&
      !(await write([], [{ environmentId, patch: { requireConnectDeviceApproval: true } }]))
    ) {
      setBusy(false);
      return;
    }
    const result = device
      ? await revokeDevice({
          environmentId,
          input: { proofKeyThumbprint: device.proofKeyThumbprint },
        })
      : await revokeClient({ environmentId, input: { sessionId: session!.sessionId } });
    const done = await reportAccessFailure(gt`Could not revoke client access`, result);
    setBusy(false);
    if (done && row.places.length === 1 && navigation.isFocused()) navigation.goBack();
  };

  const ask = () => {
    const title = gt`Revoke ${{ name: row.name }}?`;
    if (comesBack) {
      return Dialog.alert(
        title,
        [
          gt`It is signed out of ${{ computer: label }}.`,
          gt`Approval for new devices is off, so a revoked device signed in to your Zerux Connect account can connect again on its own.`,
        ].join("\n\n"),
        [
          {
            text: gt`Revoke and require approval`,
            style: "destructive",
            onPress: () => void revoke(true),
          },
          { text: gt`Revoke`, style: "destructive", onPress: () => void revoke(false) },
          { text: gt`Cancel`, style: "cancel" },
        ],
      );
    }
    void Dialog.confirm({
      title,
      message: ofAccount
        ? gt`It is signed out of ${{ computer: label }}.`
        : gt`It is signed out of ${{ computer: label }}, and needs a new pairing link to come back.`,
      confirmText: gt`Revoke`,
      destructive: true,
      onConfirm: () => void revoke(false),
    });
  };

  return (
    <SettingsSection
      title={label}
      separated
      footer={row.kind === "self" ? gt`You can't revoke the device you're using.` : undefined}
    >
      <Fact label={gt`Last connected`} value={placeState(place, nowMs, m)} />
      {system ? <Fact label={gt`System`} value={system} /> : null}
      {client?.ipAddress ? <Fact label={gt`IP address`} value={client.ipAddress} /> : null}
      {ofAccount ? <Fact label={gt`Connected through`} value="Zerux Connect" /> : null}
      {since ? (
        <Fact
          label={gt({ context: "when a device was let in" })`Paired`}
          value={formatRelativeTimeLabel(DateTime.formatIso(since), m, nowMs)}
        />
      ) : null}
      {canRevoke(place) ? (
        <ListActionRow
          icon="xmark.circle"
          tone="danger"
          label={gt`Revoke`}
          loading={busy}
          onPress={ask}
        />
      ) : null}
    </SettingsSection>
  );
}
