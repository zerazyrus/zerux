import { StackActions, useNavigation } from "@react-navigation/native";
import { Platform } from "react-native";

import { useSelectWorkspaceDetail } from "./workspace/useSelectWorkspaceDetail";
import type { WorkspaceDetail } from "./workspace/workspace-detail-selection";

/**
 * Opens a thread from another page. Android shows one detail page at a time, so it selects the
 * detail; iOS pushes it over the current page, so Back returns there.
 */
export function useOpenWorkspaceDetail() {
  const navigation = useNavigation();
  const selectDetail = useSelectWorkspaceDetail();
  return (detail: WorkspaceDetail) => {
    if (Platform.OS === "android") selectDetail(detail);
    else navigation.dispatch(StackActions.push(detail.name, detail.params));
  };
}
