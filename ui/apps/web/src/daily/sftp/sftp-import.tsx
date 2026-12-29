import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { getMessages, msg, part, plural } from "gt-react";

import { toastManager } from "~/components/ui/toast";
import type { MessageResolver } from "~/i18n/messages";
import { readProjects } from "~/state/entities";
import { callDaily } from "../call";
import { toast } from "../toast";
import { pathName, sftpErrorText } from "./sftp-actions";
import { callSftp, reloadSftpState, type SftpWorkspace } from "./sftp-store";
import type {
  SftpAppImportResult,
  SftpVsCodeImportAllResult,
  SftpVsCodeImportResult,
} from "./sftp-types";

/** A toast whose summary has one fact per line. */
function report(
  type: "success" | "warning" | "info" | "error",
  title: string,
  lines: readonly string[],
): void {
  toastManager.add({
    type,
    title,
    ...(lines.length > 0
      ? { description: <span className="whitespace-pre-line">{lines.join("\n")}</span> }
      : {}),
  });
}

const createdHosts = (hosts: readonly string[], m: MessageResolver): string[] =>
  hosts.length > 0 ? [m(msg`New SSH hosts: ${{ hosts: hosts.join(", ") }}`)] : [];

const keptProjects = (folders: readonly string[], m: MessageResolver): string[] =>
  folders.length > 0
    ? [m(msg`Already set up, left unchanged: ${{ projects: folders.map(pathName).join(", ") }}`)]
    : [];

const importedProjects = (count: number, m: MessageResolver): string =>
  m(
    msg`${plural({ count }, { one: part`Imported SFTP settings of ${{ count }} project`, other: part`Imported SFTP settings of ${{ count }} projects` })}`,
  );

function hostLines(results: readonly SftpVsCodeImportResult[], m: MessageResolver): string[] {
  const unique = (pick: (result: SftpVsCodeImportResult) => string[]) => [
    ...new Set(results.flatMap(pick)),
  ];
  const reused = unique((result) => result.hostsReused);
  const credentials = unique((result) => result.hostsNeedingCredentials);
  return [
    ...createdHosts(
      unique((result) => result.hostsCreated),
      m,
    ),
    ...(reused.length > 0
      ? [m(msg`Existing SSH hosts used: ${{ hosts: reused.join(", ") }}`)]
      : []),
    ...(credentials.length > 0
      ? [
          m(
            msg`Passwords were not copied. Sign in to ${{ hosts: credentials.join(", ") }} with an SSH key or agent.`,
          ),
        ]
      : []),
  ];
}

/** Copies the project's `.vscode/sftp.json`, replacing its connections. */
export async function importSftpFromVsCode(workspace: SftpWorkspace): Promise<void> {
  const m = await getMessages();
  try {
    const result = await callSftp<SftpVsCodeImportResult>(workspace, "importFromVsCode");
    await reloadSftpState(workspace);
    const lines = [
      ...hostLines([result], m),
      ...result.skipped.map(({ profile, reason }) => m(msg`Skipped ${{ profile }}: ${{ reason }}`)),
    ];
    const count = result.profiles.length;
    if (count === 0) return report("error", m(msg("No profile could be imported")), lines);
    const names = result.profiles.join(", ");
    report(
      result.hostsNeedingCredentials.length > 0 ? "warning" : "success",
      m(
        msg`${plural({ count }, { one: part`Imported ${{ count }} profile from VS Code: ${{ names }}`, other: part`Imported ${{ count }} profiles from VS Code: ${{ names }}` })}`,
      ),
      lines,
    );
  } catch (error) {
    toast.error(m(msg("Could not import from VS Code")), { description: sftpErrorText(error) });
  }
}

/** Copies `.vscode/sftp.json` of every project here that has no connection yet. */
export async function importAllSftpFromVsCode(workspace: SftpWorkspace): Promise<void> {
  const m = await getMessages();
  const { environmentId } = workspace;
  try {
    const summary = await callDaily<SftpVsCodeImportAllResult>(
      environmentId,
      "sftp",
      "importAllFromVsCode",
      {
        workspacePaths: readProjects()
          .filter((project) => project.environmentId === environmentId)
          .map((project) => project.workspaceRoot),
      },
    );
    await reloadSftpState(workspace);
    const lines = [
      ...summary.imported.map(
        ({ workspacePath, profiles }) =>
          `${pathName(workspacePath)}: ${profiles.join(", ") || "—"}`,
      ),
      ...hostLines(summary.imported, m),
      ...keptProjects(summary.alreadyConfigured, m),
      ...summary.failed.map(({ workspacePath, error }) =>
        m(msg`${{ project: pathName(workspacePath) }} failed: ${{ error }}`),
      ),
    ];
    const incomplete =
      summary.failed.length > 0 ||
      summary.imported.some((result) => result.hostsNeedingCredentials.length > 0);
    if (summary.imported.length > 0) {
      const title = importedProjects(summary.imported.length, m);
      report(incomplete ? "warning" : "success", title, lines);
    } else if (incomplete) {
      report("error", m(msg("Could not import from VS Code")), lines);
    } else {
      report("info", m(msg("No project needed importing")), lines);
    }
  } catch (error) {
    toast.error(m(msg("Could not import from VS Code")), { description: sftpErrorText(error) });
  }
}

/** Whether another app on the server's computer has connections to take over. */
export const canImportFromApp = (environmentId: EnvironmentId): Promise<boolean> =>
  callDaily<boolean>(environmentId, "sftp", "canImportFromCodezera", {});

/** Takes over that app's connections and hosts, for the folders that have none here. */
export async function importSftpFromApp(workspace: SftpWorkspace): Promise<void> {
  const m = await getMessages();
  try {
    const { imported, alreadyConfigured, hosts } = await callDaily<SftpAppImportResult>(
      workspace.environmentId,
      "sftp",
      "importFromCodezera",
      {},
    );
    await reloadSftpState(workspace);
    const count = imported.length;
    report(
      count > 0 ? "success" : "info",
      count > 0 ? importedProjects(count, m) : m(msg("No project needed importing")),
      [
        ...(count > 0 ? [imported.map(pathName).join(", ")] : []),
        ...createdHosts(hosts, m),
        ...keptProjects(alreadyConfigured, m),
      ],
    );
  } catch (error) {
    toast.error(m(msg("Could not import the connections")), { description: sftpErrorText(error) });
  }
}
