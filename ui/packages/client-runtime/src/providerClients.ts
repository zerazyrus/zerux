import { isProviderDriverKind, ProviderDriverKind } from "@zerux/contracts/providerInstance";
import {
  AntigravitySettings,
  ClaudeSettings,
  CodexSettings,
  OmpSettings,
} from "@zerux/contracts/settings";
import { acpRegistryClient } from "@zerux/provider-acp-registry/client";
import { makeProviderClientRegistry } from "@zerux/provider-core/client";
import { modelShortName } from "@zerux/provider-core/modelShortName";

/** The agents the Zerux server runs. Any other one is found through the ACP Registry. */
export const providerClients = makeProviderClientRegistry([
  {
    driverKind: ProviderDriverKind.make("codex"),
    label: "Codex",
    modelFamilies: ["GPT-", "GPT "],
    acpRegistryAgentIds: ["codex-acp"],
    settingsSchema: CodexSettings,
  },
  {
    driverKind: ProviderDriverKind.make("claudeAgent"),
    label: "Claude",
    modelFamilies: ["Claude "],
    acpRegistryAgentIds: ["claude-acp"],
    settingsSchema: ClaudeSettings,
  },
  {
    driverKind: ProviderDriverKind.make("antigravity"),
    label: "Antigravity",
    modelFamilies: ["Gemini "],
    acpRegistryAgentIds: ["antigravity-acp"],
    settingsSchema: AntigravitySettings,
    nativeCommandsShadowSkills: true,
  },
  {
    driverKind: ProviderDriverKind.make("omp"),
    label: "OMP",
    // The transparent mark of omp.sh; its favicon has a dark square behind it.
    icon: {
      viewBox: "0 0 64 64",
      fill: { light: "#a855f7", dark: "#a855f7" },
      paths: [
        {
          d: "M10 14h44v9H43v33h-9V23h-9v22h-9V23H10z",
          gradient: {
            x1: 10,
            y1: 14,
            x2: 54,
            y2: 56,
            stops: [
              { offset: 0, color: "#f84fcc" },
              { offset: 0.5, color: "#9362f4" },
              { offset: 1, color: "#00dbe4" },
            ],
          },
        },
      ],
    },
    settingsSchema: OmpSettings,
  },
  acpRegistryClient,
]);

export function getProviderClient(driver: string | null | undefined) {
  return isProviderDriverKind(driver) ? providerClients.get(driver) : undefined;
}

export function resolveModelShortName(
  model: { readonly name: string; readonly shortName?: string | undefined },
  driverKind: ProviderDriverKind | null | undefined,
): string | undefined {
  if (model.shortName) return model.shortName;
  const families = driverKind ? providerClients.get(driverKind)?.modelFamilies : undefined;
  return modelShortName(model.name, families ?? []);
}
