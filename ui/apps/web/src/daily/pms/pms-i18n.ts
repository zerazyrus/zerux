import vietnamese from "./vi.json";

const TEXTS: Readonly<Record<string, string>> = vietnamese;

/** CloudGO PMS is a Vietnamese system, so its screens read Vietnamese whatever the app language is. */
export function translate(
  key: string,
  english: string,
  values: Readonly<Record<string, unknown>> = {},
): string {
  return (TEXTS[key] ?? english).replace(/{{(\w+)}}/g, (whole, name: string) =>
    String(values[name] ?? whole),
  );
}
