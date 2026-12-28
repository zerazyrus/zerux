import { useGT } from "gt-react-native";
import { useState } from "react";
import { View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import * as Dialog from "../../components/ui/Dialog";
import { ErrorBanner } from "../../components/ui/ErrorBanner";
import { ListInputRow } from "../../components/ui/ListInputRow";
import { ListSection } from "../../components/ui/ListSection";
import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { AccountComputers } from "./AccountComputers";
import { asksServer, signIn, signOut, useAccount } from "./account";

/** Signing in, or what the account has when signed in. */
export function AccountView({ onClose }: { readonly onClose: () => void }) {
  const gt = useGT();
  const insets = useSafeAreaInsets();
  const account = useAccount();
  return (
    <View className="flex-1 bg-sheet">
      <View className="flex-row items-center justify-between gap-3 px-5 pb-2 pt-5">
        <Text accessibilityRole="header" className="text-xl font-zerux-bold">
          {gt`Account`}
        </Text>
        <Button size="compact" label={gt`Done`} onPress={onClose} />
      </View>
      <ScreenScrollView
        className="flex-1"
        automaticallyAdjustKeyboardInsets
        keyboardShouldPersistTaps="handled"
        contentContainerClassName="gap-5 px-5 pt-3"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        {account.isSignedIn ? <SignedIn /> : <SignedOut onDone={onClose} />}
      </ScreenScrollView>
    </View>
  );
}

function SignedOut({ onDone }: { readonly onDone: () => void }) {
  const gt = useGT();
  const account = useAccount();
  const [server, setServer] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const address = server ?? account.server;
  const shown = problem ?? account.problem;

  const start = () => {
    setBusy(true);
    setProblem(null);
    void signIn(address)
      .then((signedIn) => {
        if (signedIn) onDone();
      })
      .catch((error: unknown) => setProblem(error instanceof Error ? error.message : String(error)))
      .finally(() => setBusy(false));
  };

  return (
    <>
      <Text className="text-base text-foreground-muted">
        {gt`Sign in with the Google account you use on your computers. They connect to this phone by themselves.`}
      </Text>
      {shown ? <ErrorBanner message={shown} /> : null}
      {asksServer ? (
        <ListSection title={gt`Account server`}>
          <ListInputRow
            accessibilityLabel={gt`Account server`}
            keyboard="url"
            placeholder="connect.example.com"
            value={address}
            onChangeText={setServer}
          />
        </ListSection>
      ) : null}
      <Button
        fullWidth
        tone="primary"
        label={gt`Sign in with Google`}
        loading={busy}
        disabled={!account.isLoaded || address.trim() === ""}
        onPress={start}
      />
    </>
  );
}

function SignedIn() {
  const gt = useGT();
  const account = useAccount();
  const [busy, setBusy] = useState(false);
  const leave = () =>
    Dialog.alert(
      gt`Sign out?`,
      gt`The computers of this account are taken off this phone. Their threads stay on the computers.`,
      [
        { text: gt`Cancel`, style: "cancel" },
        {
          text: gt`Sign out`,
          style: "destructive",
          onPress: () => {
            setBusy(true);
            void signOut().finally(() => setBusy(false));
          },
        },
      ],
    );
  return (
    <>
      <View className="gap-1 px-1">
        <Text className="text-base font-zerux-medium">{account.email ?? gt`Signed in`}</Text>
        <Text className="text-sm text-foreground-muted">{account.server}</Text>
      </View>
      {account.problem ? <ErrorBanner message={account.problem} /> : null}
      <AccountComputers />
      <Button fullWidth tone="danger" label={gt`Sign out`} loading={busy} onPress={leave} />
    </>
  );
}
