import { T, useGT, useLocale, Var } from "gt-react-native";
import { NativeScrollView } from "../../native/NativeScrollViewMarker";
import { LegendList } from "@legendapp/list/react-native";
import { useAtomValue } from "@effect/atom-react";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { speechModelMatchesSearch } from "@zerux/client-runtime/speech-model-search";
import * as AsyncResult from "effect/reactivity/AsyncResult";
import { useState } from "react";
import { View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppBar } from "../../components/ui/AppBar";
import type { AppBarSearch } from "../../components/ui/AppBar.types";
import { AppText as Text } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { ScreenContent } from "../../components/ui/ScreenContent";
import { useSearchToolbarInset } from "../../components/ui/useBarInset";
import { cn } from "../../lib/cn";
import { useEnvironments } from "../../state/environments";
import { voiceSpeechBenchmarksAtom } from "../voice-input/voiceDestination";
import { deviceSpeechLanguage, useVoiceModels, VoiceModelRow } from "./VoiceModelSection";

export function SettingsVoiceModelsRouteScreen({
  route,
}: StaticScreenProps<{ readonly environmentId: EnvironmentId }>) {
  const gt = useGT();
  const locale = useLocale();
  const { environments } = useEnvironments();
  const label =
    environments.find((environment) => environment.environmentId === route.params.environmentId)
      ?.label ?? gt`This environment`;
  const voice = useVoiceModels(route.params.environmentId, label);
  const benchmarks = new Map(
    (
      AsyncResult.getOrElse(
        useAtomValue(voiceSpeechBenchmarksAtom(route.params.environmentId)),
        () => null,
      )?.models ?? []
    ).map((model) => [model.id, model.benchmark]),
  );
  const language = deviceSpeechLanguage();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const [query, setQuery] = useState("");
  const search: AppBarSearch = {
    value: query,
    onChangeText: setQuery,
    placeholder: gt`Search models or languages`,
    clearAccessibilityLabel: gt`Clear model search`,
    mode: "inline",
    compactToolbar: true,
  };
  const searchToolbarInset = useSearchToolbarInset(search);
  const searching = query.trim() !== "";
  // Catalog order, not state order: re-sorting when a download finishes would move rows under a tap.
  const models = voice.models
    .map((model) => {
      const benchmark = benchmarks.get(model.id);
      return benchmark ? { ...model, benchmark } : model;
    })
    .filter((model) => speechModelMatchesSearch(model, query, locale));
  return (
    <View className="flex-1 bg-sheet" collapsable={false}>
      <AppBar
        title={gt`Transcription models`}
        hideBottomBorder
        onClose={() => navigation.goBack()}
        closeAccessibilityLabel={gt`Close transcription models`}
        search={search}
      />
      <ScreenContent avoidsKeyboard>
        <LegendList
          renderScrollComponent={NativeScrollView}
          data={models}
          keyExtractor={(model) => model.id}
          extraData={{ voice, language, count: models.length }}
          estimatedItemSize={72}
          recycleItems
          className="flex-1"
          contentInsetAdjustmentBehavior="automatic"
          automaticallyAdjustKeyboardInsets
          keyboardDismissMode="interactive"
          keyboardShouldPersistTaps="handled"
          showsVerticalScrollIndicator={false}
          contentContainerStyle={{
            paddingHorizontal: 16,
            paddingTop: 16,
            paddingBottom: searchToolbarInset
              ? searchToolbarInset + 16
              : Math.max(insets.bottom, 16) + 16,
          }}
          ListHeaderComponent={
            voice.canManage ? undefined : (
              <Text className="pb-3 text-xs text-foreground-muted">
                <T>
                  This connection can’t change settings on <Var>{label}</Var>.
                </T>
              </Text>
            )
          }
          renderItem={({ item, index }) => (
            <View
              className={cn(
                "overflow-hidden",
                index === 0 && "rounded-t-2xl",
                index === models.length - 1 && "rounded-b-2xl",
              )}
            >
              <VoiceModelRow model={item} voice={voice} separated={index > 0} language={language} />
            </View>
          )}
          ListEmptyComponent={
            voice.loading ? (
              <AppActivityIndicator className="my-8" />
            ) : voice.failed && voice.models.length === 0 ? (
              <EmptyState
                title={gt`Couldn’t load transcription models`}
                detail={gt`${{ environment: label }} didn’t return its model list.`}
                actionLabel={gt`Try again`}
                onAction={voice.retry}
                variant="plain"
              />
            ) : (
              <EmptyState
                title={searching ? gt`No models match` : gt`No transcription models`}
                detail={
                  searching
                    ? gt`Try another name or language.`
                    : gt`${{ environment: label }} has no models to list.`
                }
                variant="plain"
              />
            )
          }
        />
      </ScreenContent>
    </View>
  );
}
