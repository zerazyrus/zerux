import { type AccessComputer } from "@zerux/client-runtime/access-clients";
import { describeDevice, unseenDevices } from "@zerux/client-runtime/account-devices";
import { runAtomCommand } from "@zerux/client-runtime/state/runtime";
import type { AuthConnectDevice, AuthPairingLink } from "@zerux/contracts/auth";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { getMessages, msg, part, plural } from "gt-react-native";
import { useEffect } from "react";

import * as Dialog from "../../components/ui/Dialog";
import { rootNavigationRef, whenRootNavigationReady } from "../../lib/rootNavigation";
import { loadPreferences, updatePreferences } from "../../persistence/imperative";
import { appAtomRegistry } from "../../state/atom-registry";
import { authEnvironment } from "../../state/auth";
import { useAccessComputers } from "../settings/access/accessComputers";
import { openSettings } from "../settings/settings-navigation";
import { createPromptQueue } from "./promptQueue";

/**
 * Asks about devices waiting to be let in on a connected environment, and tells about those that
 * got in through the account unasked.
 */
export function DeviceApprovalCoordinator() {
  const computers = useAccessComputers();
  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- what the environments report opens native alerts
  useEffect(() => {
    latest = computers;
    offerRequests(computers);
    void offerNewDevices(computers);
  }, [computers]);
  return null;
}

let latest: ReadonlyArray<AccessComputer> = [];

interface RequestPrompt {
  readonly id: string;
  readonly computer: AccessComputer;
  readonly link: AuthPairingLink;
}

const isWaiting = ({ computer, link }: RequestPrompt) =>
  latest.some(
    ({ access, environmentId }) =>
      environmentId === computer.environmentId &&
      access?.pairingLinks.some(({ id }) => id === link.id),
  );

const requests = createPromptQueue<RequestPrompt>((prompt, answer) => {
  void (async () => {
    const m = await getMessages();
    const { computer, link } = prompt;
    const { environmentId } = computer;
    const request = link.connectDeviceRequest;
    // It may have expired or been answered elsewhere while another alert was open.
    if (!request || !isWaiting(prompt) || link.expiresAt.epochMilliseconds <= Date.now()) {
      return answer("done");
    }
    const settle = (failure: string, wentThrough: Promise<boolean | null>) =>
      void wentThrough.then((done) => {
        if (done === true) return answer("done");
        const gone = done === false || !isWaiting(prompt);
        const close = () => answer(gone ? "done" : "retry");
        Dialog.alert(
          gone ? m(msg("Request no longer waiting")) : failure,
          gone
            ? m(msg("It expired or was answered elsewhere."))
            : m(msg("The request is still waiting. Try again.")),
          [{ text: m(msg("OK")), onPress: close }],
          { onDismiss: close },
        );
      });
    Dialog.alert(
      m(msg("Approve this device?")),
      m(
        msg`${{ device: describeDevice(request.client, m) }} wants to connect to ${{ environment: computer.label }}. Approve only if it shows code ${{ code: request.verificationCode }}.`,
      ),
      [
        {
          text: m(msg("Deny")),
          onPress: () =>
            settle(
              m(msg("Could not deny the device")),
              runAtomCommand(
                appAtomRegistry,
                authEnvironment.revokePairingLink,
                { environmentId, input: { id: link.id } },
                { reportFailure: false },
              ).then((result) => (result._tag === "Success" ? result.value.revoked : null)),
            ),
        },
        {
          text: m(msg("Approve")),
          onPress: () =>
            settle(
              m(msg("Could not approve the device")),
              runAtomCommand(
                appAtomRegistry,
                authEnvironment.approveDevice,
                { environmentId, input: { pairingLinkId: link.id } },
                { reportFailure: false },
              ).then((result) => (result._tag === "Success" ? result.value : null)),
            ),
        },
      ],
      // Another dialog took the screen; the request is offered again on the next update.
      { cancelable: false, onDismiss: () => answer("later") },
    );
  })();
});

function offerRequests(computers: ReadonlyArray<AccessComputer>): void {
  requests.drop((prompt) => !isWaiting(prompt));
  requests.offer(
    computers
      .flatMap((computer) =>
        (computer.access?.pairingLinks ?? [])
          .filter((link) => link.connectDeviceRequest !== undefined)
          .map((link) => ({ id: link.id, computer, link })),
      )
      .sort(
        (left, right) =>
          left.link.createdAt.epochMilliseconds - right.link.createdAt.epochMilliseconds,
      ),
  );
}

interface Arrival {
  readonly computer: AccessComputer;
  readonly unseen: ReadonlyArray<AuthConnectDevice>;
  readonly newest: number;
}

/** What each environment knows that this phone has not told about; null while that is unknown. */
async function arrivals(
  computers: ReadonlyArray<AccessComputer>,
): Promise<ReadonlyArray<Arrival & { readonly seen: number | undefined }> | null> {
  const preferences = await loadPreferences().catch(() => null);
  if (preferences === null) return null;
  return computers.flatMap((computer) => {
    const { access } = computer;
    if (access?.connectDevices === undefined) return [];
    const { clientSessions, connectDevices } = access;
    const seen = preferences.accountDevicesSeenThrough?.[computer.environmentId];
    return [{ computer, seen, ...unseenDevices({ clientSessions, connectDevices }, seen) }];
  });
}

const markSeen = (targets: ReadonlyArray<Arrival>) =>
  updatePreferences(({ accountDevicesSeenThrough: current = {} }) => ({
    accountDevicesSeenThrough: {
      ...current,
      ...Object.fromEntries(
        targets.map(({ computer: { environmentId }, newest }) => [
          environmentId,
          Math.max(current[environmentId] ?? 0, newest),
        ]),
      ),
    },
  })).catch(() => undefined);

const isNews = ({ computer, unseen }: Arrival) => !computer.approvalRequired && unseen.length > 0;

async function offerNewDevices(computers: ReadonlyArray<AccessComputer>): Promise<void> {
  const all = (await arrivals(computers)) ?? [];
  // Devices approved by hand are already known, so those environments only move their mark.
  const quiet = all.filter((one) => !isNews(one) && one.seen !== one.newest);
  if (quiet.length > 0) await markSeen(quiet);
  const news = all.filter(isNews);
  notices.offer(
    news.map(({ computer: { environmentId }, newest }) => ({
      id: `${environmentId}:${newest}`,
      environmentId,
    })),
  );
}

// One alert covers every environment. The notices still queued behind it then find nothing new.
const notices = createPromptQueue<{ readonly id: string; readonly environmentId: EnvironmentId }>(
  (_notice, answer) => {
    void (async () => {
      const m = await getMessages();
      const news = ((await arrivals(latest)) ?? []).filter(isNews);
      const [first] = news;
      if (first === undefined) return answer("done");
      // Each environment knows a device of the account by the same id, so it counts once.
      const devices = [
        ...new Map(
          news.flatMap(({ unseen }) => unseen.map((one) => [one.proofKeyThumbprint, one])),
        ).values(),
      ];
      const settle = () => void markSeen(news).then(() => answer("done"));
      Dialog.alert(
        news.length === 1
          ? m(msg`New device signed in to ${{ environmentLabel: first.computer.label }}`)
          : m(
              msg`New device signed in to ${plural(
                { count: news.length },
                {
                  one: part`${{ count: news.length }} environment`,
                  other: part`${{ count: news.length }} environments`,
                },
              )}`,
            ),
        devices.length === 1
          ? m(
              msg`${{ device: describeDevice(devices[0]!.client, m) }} connected through ${{ product: "Zerux Connect" }}. Not you? Review it.`,
            )
          : m(
              msg`${plural(
                { count: devices.length },
                {
                  one: part`${{ count: devices.length }} device`,
                  other: part`${{ count: devices.length }} devices`,
                },
              )} connected through ${{ product: "Zerux Connect" }}. Not you? Review them.`,
            ),
        [
          {
            text: m(msg({ context: "verb, opens the device in settings" })`Review`),
            onPress: () => {
              settle();
              whenRootNavigationReady(() => openSettings(rootNavigationRef, "SettingsAccess"));
            },
          },
          { text: m(msg("OK")), onPress: settle },
        ],
        // Another dialog took the screen; the notice shows again on the next update.
        { onDismiss: () => answer("later") },
      );
    })();
  },
);
