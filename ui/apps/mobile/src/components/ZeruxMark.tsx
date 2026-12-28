import { Image } from "expo-image";

export const APP_ICON_SOURCE = require("../../assets/mark.png");

/** The Zerux logo as an inline icon. */
export function ZeruxMark(props: { readonly size: number }) {
  return (
    <Image
      accessibilityLabel="Zerux"
      accessibilityIgnoresInvertColors
      source={APP_ICON_SOURCE}
      style={{ width: props.size, height: props.size }}
    />
  );
}
