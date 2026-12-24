import appIconUrl from "../../../../assets/zerux/128x128@2x.png";

/** The Zerux logo, sized by `className` like the inline icons around it. */
export function ZeruxMark(props: {
  readonly className?: string;
  readonly "aria-label"?: string;
  readonly "aria-hidden"?: boolean;
}) {
  return (
    <img
      src={appIconUrl}
      alt={props["aria-label"] ?? ""}
      aria-hidden={props["aria-hidden"]}
      className={props.className}
    />
  );
}
