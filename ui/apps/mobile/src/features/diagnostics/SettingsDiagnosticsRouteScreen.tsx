import * as Application from "expo-application";
import Constants from "expo-constants";
import * as Device from "expo-device";
import { T, useGT, useMessages } from "gt-react-native";
import { useState } from "react";
import { View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { ListActionRow } from "../../components/ui/ListActionRow";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { useRemoteConnectionStatus } from "../../state/use-remote-environment-registry";
import { environmentStatusText } from "../connection/environmentStatusText";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { SettingsSection } from "../settings/components/SettingsSection";

export function SettingsDiagnosticsRouteScreen() {
  const insets = useSafeAreaInsets();
  const gt = useGT();
  const m = useMessages();
  const { connectedEnvironments } = useRemoteConnectionStatus();
  const [copiedReport, setCopiedReport] = useState<string | null>(null);

  const version = Constants.expoConfig?.version ?? "0.0.0";
  const build = Application.nativeBuildVersion;
  const device = [
    { label: gt`App version`, value: build ? `${version} (${build})` : version },
    { label: gt`Device`, value: Device.modelName ?? gt`Unknown` },
    {
      label: gt`Operating system`,
      value: [Device.osName, Device.osVersion].filter(Boolean).join(" ") || gt`Unknown`,
    },
  ];
  const environments = connectedEnvironments.map((environment) => ({
    id: environment.environmentId,
    label: environment.environmentLabel,
    value: environment.isEnabled
      ? environmentStatusText(
          {
            phase: environment.connectionState,
            error: environment.connectionError,
            ...(environment.i18nConnectionError === undefined
              ? {}
              : { i18nError: environment.i18nConnectionError }),
            traceId: environment.connectionErrorTraceId,
          },
          m,
        )
      : gt({ context: "environment is switched off" })`Off`,
  }));
  const report = [...device, ...environments]
    .map(({ label, value }) => `${label}: ${value}`)
    .join("\n");
  const copied = copiedReport === report;

  return (
    <SettingsScreen title={gt`Diagnostics`}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        <SettingsSection title={gt`This device`}>
          {device.map(({ label, value }) => (
            <DiagnosticRow key={label} label={label} value={value} />
          ))}
        </SettingsSection>
        {environments.length > 0 ? (
          <SettingsSection title={gt`Environments`}>
            {environments.map(({ id, label, value }) => (
              <DiagnosticRow key={id} label={label} value={value} />
            ))}
          </SettingsSection>
        ) : null}
        <View className="gap-3">
          <SettingsSection>
            <ListActionRow
              icon={copied ? "checkmark" : "doc.on.doc"}
              label={copied ? gt`Copied` : gt`Copy diagnostics`}
              onPress={() =>
                void tryCopyTextWithHaptic(report, { target: "diagnostics" }).then((ok) => {
                  if (ok) setCopiedReport(report);
                })
              }
            />
          </SettingsSection>
          <Text className="px-2 text-sm leading-normal text-foreground-muted">
            <T>
              Diagnostics stay on this device until you copy them. They include the names of your
              environments, so read them over before sharing.
            </T>
          </Text>
        </View>
      </ScrollView>
    </SettingsScreen>
  );
}

function DiagnosticRow(props: { readonly label: string; readonly value: string }) {
  return (
    <View className="gap-0.5 p-4">
      <Text className="text-base text-foreground">{props.label}</Text>
      <Text selectable className="text-sm text-foreground-muted">
        {props.value}
      </Text>
    </View>
  );
}
