import { readLocalApi } from "~/localApi";
import { failureText } from "./call";
import { toast } from "./toast";

/** Opens a link in the system browser. */
export function openUrl(url: string): void {
  readLocalApi()
    ?.shell.openExternal(url)
    .catch((error: unknown) => toast.error(failureText(error)));
}
