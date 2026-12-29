/** The English of the PMS screens, with its values filled in. What PMS sends stays as PMS wrote it. */
export function pmsText(english: string, values: Readonly<Record<string, unknown>> = {}): string {
  return english.replace(/{{(\w+)}}/g, (whole, name: string) => String(values[name] ?? whole));
}
