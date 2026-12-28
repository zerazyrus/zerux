import { useGT } from "gt-react-native";
import { Platform, View } from "react-native";

import { IPAD_HOME_TITLE_OFFSET } from "../lib/layoutMetrics";
import { NATIVE_WORKSPACE_COLUMNS_SUPPORTED } from "../native/NativeWorkspaceColumns";
import { AppText as Text } from "./ui/AppText";

const BRAND_MAX_FONT_SCALE = 1.4;

export function brandTitleOffset(): number {
  return Platform.OS === "ios" && Platform.isPad && !NATIVE_WORKSPACE_COLUMNS_SUPPORTED
    ? IPAD_HOME_TITLE_OFFSET
    : 0;
}

export function CompactBrandTitle(props: {
  readonly allowFontScaling?: boolean;
  readonly accessibilityLabel?: string;
}) {
  const gt = useGT();
  return (
    <View
      aria-level={1}
      accessibilityLabel={props.accessibilityLabel ?? gt`Zerux, Threads`}
      accessible
      role="heading"
      style={{ marginLeft: brandTitleOffset() }}
    >
      <Text
        allowFontScaling={props.allowFontScaling}
        maxFontSizeMultiplier={BRAND_MAX_FONT_SCALE}
        className="font-zerux-bold text-foreground"
        style={{ fontSize: 21, letterSpacing: -0.5 }}
      >
        Zerux
      </Text>
    </View>
  );
}
