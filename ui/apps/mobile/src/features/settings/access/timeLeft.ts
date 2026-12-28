import type { useGT } from "gt-react-native";

/** How long a pairing link still works. */
export function formatTimeLeft(leftMs: number, gt: ReturnType<typeof useGT>): string {
  const seconds = Math.max(0, Math.floor(leftMs / 1000));
  if (seconds === 0) return gt`Expired`;
  const time = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  return gt`Expires in ${{ duration: time }}`;
}
