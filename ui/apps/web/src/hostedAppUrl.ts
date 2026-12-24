import { DEFAULT_HOSTED_APP_URL } from "@zerux/shared/connectAuth";

export function configuredHostedAppUrl(): string {
  return import.meta.env.VITE_HOSTED_APP_URL?.trim() || DEFAULT_HOSTED_APP_URL;
}
