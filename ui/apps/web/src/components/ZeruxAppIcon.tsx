// The app icon shown where the source-control sign-in names this app.
import appIconUrl from "../../../../assets/zerux/128x128@2x.png";

export function ZeruxAppIcon(props: { readonly className?: string }) {
  return <img src={appIconUrl} alt="" className={props.className} />;
}
