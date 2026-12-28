import { StackActions, useNavigation } from "@react-navigation/native";

/** Back from a thread; a thread that is the first screen returns to the list instead. */
export function useBackToThreadList(): () => void {
  const navigation = useNavigation();
  return () => {
    if (navigation.canGoBack()) navigation.goBack();
    else navigation.dispatch(StackActions.replace("Home"));
  };
}
