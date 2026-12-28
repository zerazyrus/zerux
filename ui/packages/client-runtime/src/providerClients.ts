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
