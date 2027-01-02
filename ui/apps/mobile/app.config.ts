import type { ExpoConfig } from "expo/config";

// Expo's TypeScript setup otherwise installs `typescript` on every start.
process.env.EXPO_NO_TYPESCRIPT_SETUP = "1";

const bundleIdentifier = process.env.ZERUX_IOS_BUNDLE_ID ?? "net.thezera.zerux.mobile";

const microphonePermission =
  "Allow Zerux to use your microphone for voice input and video recording.";

const config: ExpoConfig = {
  name: process.env.ZERUX_IOS_NAME ?? "Zerux",
  slug: "zerux",
  platforms: ["ios"],
  scheme: "zerux",
  version: process.env.ZERUX_VERSION ?? "0.0.0",
  orientation: "portrait",
  icon: "./assets/icon.png",
  userInterfaceStyle: "automatic",
  ios: {
    supportsTablet: true,
    bundleIdentifier,
    buildNumber: process.env.ZERUX_BUILD_NUMBER ?? "1",
    infoPlist: {
      UISupportedInterfaceOrientations: [
        "UIInterfaceOrientationPortrait",
        "UIInterfaceOrientationLandscapeLeft",
        "UIInterfaceOrientationLandscapeRight",
      ],
      // Computers on the local network are reached over http.
      NSAppTransportSecurity: {
        NSAllowsArbitraryLoads: true,
      },
      NSLocalNetworkUsageDescription:
        "Allow Zerux to connect to your computers on the local network.",
      // Built with the iOS 27 SDK, only view controllers can hide or style the status bar.
      UIViewControllerBasedStatusBarAppearance: true,
      NSPhotoLibraryAddUsageDescription:
        "Allow Zerux to save images and videos to your photo library.",
      // System picture in picture needs background audio to start and survive outside the app.
      UIBackgroundModes: ["audio"],
      ITSAppUsesNonExemptEncryption: false,
    },
  },
  plugins: [
    "expo-asset",
    [
      "expo-font",
      {
        ios: {
          fonts: [
            "@expo-google-fonts/dm-sans/400Regular/DMSans_400Regular.ttf",
            "@expo-google-fonts/dm-sans/500Medium/DMSans_500Medium.ttf",
            "@expo-google-fonts/dm-sans/700Bold/DMSans_700Bold.ttf",
            "./assets/fonts/MesloLGS-NF-Regular.ttf",
            "./assets/fonts/MesloLGS-NF-Bold.ttf",
          ],
        },
      },
    ],
    "expo-secure-store",
    "expo-sqlite",
    "expo-web-browser",
    "expo-quick-actions",
    [
      "expo-audio",
      { microphonePermission, enableBackgroundPlayback: true, enableBackgroundRecording: false },
    ],
    [
      "expo-camera",
      {
        cameraPermission:
          "Allow Zerux to use your camera to scan pairing codes and to take photos and videos to attach.",
        microphonePermission,
        barcodeScannerEnabled: true,
      },
    ],
    ["expo-image-picker", { photosPermission: false, microphonePermission }],
    [
      "expo-splash-screen",
      {
        image: "./assets/mark.png",
        imageWidth: 112,
        backgroundColor: "#ffffff",
        dark: { backgroundColor: "#000000" },
      },
    ],
    ["expo-build-properties", { ios: { deploymentTarget: "18.0" } }],
    "./plugins/withIosCocoaPodsUuidCache.cjs",
    // Compile out the unused pedometer to avoid an iOS motion purpose string.
    ["expo-sensors", { motionPermission: false }],
    // A free Apple ID cannot sign these.
    "./plugins/withoutIosPersonalTeamCapabilities.cjs",
  ],
  extra: {
    /** The account server the app offers at once; without it the user types an address. */
    connectUrl: process.env.ZERUX_CONNECT_URL ?? "",
  },
  experiments: {
    reactCompiler: true,
  },
};

export default config;
