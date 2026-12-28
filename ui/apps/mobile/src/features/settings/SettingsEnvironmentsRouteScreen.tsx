import { useGT } from "gt-react-native";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useNavigation } from "@react-navigation/native";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useState } from "react";
import { View } from "react-native";
import { RefreshControl } from "../../components/ui/RefreshControl";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";

import { SettingsScreen } from "./components/SettingsScreen";
import { LocalEnvironmentList } from "../connection/LocalEnvironmentList";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { useRemoteConnections } from "../../state/use-remote-environment-registry";
import { AccountComputers } from "../account/AccountComputers";
import { refreshAccount, useAccount } from "../account/account";

export function SettingsEnvironmentsRouteScreen() {
  const gt = useGT();
  const {
    connectedEnvironments,
    onReconnectEnvironment,
    onRemoveEnvironmentPress,
    onSetEnvironmentEnabled,
    onSetEnvironmentPinned,
    onUpdateEnvironment,
  } = useRemoteConnections();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const pinnedEnvironments = connectedEnvironments.filter((environment) => environment.isPinned);
  const otherEnvironments = connectedEnvironments.filter((environment) => !environment.isPinned);
  const headerIconColor = useUniwindTheme()["--color-icon"];
  const { isSignedIn } = useAccount();
  const [refreshing, setRefreshing] = useState(false);
  const refresh = () => {
    setRefreshing(true);
    void refreshAccount().finally(() => setRefreshing(false));
  };

  const openEnvironment = (environmentId: EnvironmentId) => {
    navigation.navigate("SettingsEnvironmentDetail", { environmentId });
  };

  return (
    <SettingsScreen
      title={gt`Environments`}
      refresh={
        isSignedIn
          ? {
              accessibilityLabel: gt`Refresh computers`,
              disabled: refreshing,
              onPress: refresh,
            }
          : undefined
      }
      actions={[
        {
          accessibilityLabel: gt`Add environment`,
          icon: "plus",
          tintColor: headerIconColor,
          onPress: () => navigation.navigate("SettingsEnvironmentNew"),
        },
      ]}
    >
      <ScrollView
        alwaysBounceVertical
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="px-5 pt-4"
        contentContainerStyle={{
          paddingBottom: Math.max(insets.bottom, 18) + 18,
        }}
        refreshControl={
          isSignedIn ? <RefreshControl refreshing={refreshing} onRefresh={refresh} /> : undefined
        }
      >
        {pinnedEnvironments.length > 0 ? (
          <View collapsable={false} className="mb-5 gap-3">
            <View className="px-1">
              <Text className="text-sm font-zerux-bold text-foreground-muted">
                {gt({ context: "section heading for pinned environments" })`Pinned`.toUpperCase()}
              </Text>
            </View>
            <LocalEnvironmentList
              environments={pinnedEnvironments}
              expandedId={null}
              onToggle={openEnvironment}
              opensDetails
              onReconnect={onReconnectEnvironment}
              onRemove={onRemoveEnvironmentPress}
              onSetEnabled={onSetEnvironmentEnabled}
              onSetPinned={onSetEnvironmentPinned}
              onUpdate={onUpdateEnvironment}
            />
          </View>
        ) : null}

        {otherEnvironments.length > 0 || pinnedEnvironments.length === 0 ? (
          <View collapsable={false} className={pinnedEnvironments.length > 0 ? "gap-3" : undefined}>
            {pinnedEnvironments.length > 0 ? (
              <View className="px-1">
                <Text className="text-sm font-zerux-bold text-foreground-muted">
                  {gt({
                    context: "section heading for unpinned environments",
                  })`Other environments`.toUpperCase()}
                </Text>
              </View>
            ) : null}
            <LocalEnvironmentList
              environments={otherEnvironments}
              expandedId={null}
              onToggle={openEnvironment}
              opensDetails
              onReconnect={onReconnectEnvironment}
              onRemove={onRemoveEnvironmentPress}
              onSetEnabled={onSetEnvironmentEnabled}
              onSetPinned={onSetEnvironmentPinned}
              onUpdate={onUpdateEnvironment}
            />
          </View>
        ) : null}

        {isSignedIn ? (
          <View className="mt-5">
            <AccountComputers />
          </View>
        ) : null}
      </ScrollView>
    </SettingsScreen>
  );
}
