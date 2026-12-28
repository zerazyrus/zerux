import { Image } from "expo-image";
import { useEffect, type ReactNode } from "react";
import Animated, {
  Easing,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";

import { useLaunchSplashHidden } from "../../lib/launch-splash";
import { APP_ICON_SOURCE } from "../ZeruxMark";

/** The logo settles in once the launch splash is gone, and the content fades in below it. */
export function WelcomeIntro({ children }: { children: ReactNode }) {
  const reduced = useReducedMotion();
  const progress = useSharedValue(reduced ? 1 : 0);
  const splashHidden = useLaunchSplashHidden();
  const logoStyle = useAnimatedStyle(() => ({
    transform: [{ translateY: (1 - progress.get()) * 48 }],
  }));
  const contentStyle = useAnimatedStyle(() => ({ opacity: progress.get() }));

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- starts the native clock once the launch splash is gone
  useEffect(() => {
    if (splashHidden && !reduced) {
      progress.set(withTiming(1, { duration: 600, easing: Easing.out(Easing.cubic) }));
    }
  }, [progress, reduced, splashHidden]);

  return (
    <>
      <Animated.View pointerEvents="none" style={logoStyle}>
        <Image
          accessible={false}
          accessibilityIgnoresInvertColors
          source={APP_ICON_SOURCE}
          style={{ width: 112, height: 112, borderRadius: 26 }}
        />
      </Animated.View>
      <Animated.View className="mt-8 w-full max-w-[432px] items-center px-6" style={contentStyle}>
        {children}
      </Animated.View>
    </>
  );
}
