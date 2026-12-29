import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";

import { PortalContainerContext } from "~/components/ui/portal-container";
import { I18nProvider } from "~/i18n/I18nProvider";
import { OwnerWindowContext } from "~/lib/ownerWindow";
import { AppAtomRegistryProvider } from "~/rpc/atomRegistry";
import { useThreadPopoutStore } from "~/threadPopoutStore";
import { SftpCompareDialog } from "./sftp-compare-dialog";
import type { SftpWorkspace } from "./sftp-store";
import { SftpSudoPasswordDialog } from "./sftp-sudo-password-dialog";

/**
 * Shows a dialog in the window in use. Transfers also start outside the SFTP panel, from the
 * Files panel and from a save, so the dialog cannot live in one of them.
 */
function showDialog(render: (close: () => void) => ReactNode, onClosed?: () => void): void {
  const { popouts, workingKey } = useThreadPopoutStore.getState();
  const popout = popouts.find(({ key }) => key === workingKey);
  const parent = popout?.popups ?? document.body;
  const container = parent.appendChild(parent.ownerDocument.createElement("div"));
  const root = createRoot(container);
  let open = true;
  const close = () => {
    if (!open) return;
    open = false;
    popout?.window.removeEventListener("pagehide", close);
    // React warns when a root is unmounted inside its own event handler.
    setTimeout(() => {
      root.unmount();
      container.remove();
    });
    onClosed?.();
  };
  popout?.window.addEventListener("pagehide", close);
  root.render(
    <I18nProvider>
      <AppAtomRegistryProvider>
        <OwnerWindowContext value={popout?.window ?? null}>
          <PortalContainerContext value={popout?.popups}>{render(close)}</PortalContainerContext>
        </OwnerWindowContext>
      </AppAtomRegistryProvider>
    </I18nProvider>,
  );
}

let openPrompt: Promise<string | null> | null = null;

/**
 * Asks for the login user's sudo password; null when cancelled. Uploads that fail together
 * share one dialog.
 */
export function promptSudoPassword(account: string, wrong: boolean): Promise<string | null> {
  openPrompt ??= new Promise<string | null>((resolve) => {
    let password: string | null = null;
    showDialog(
      (close) => (
        <SftpSudoPasswordDialog
          account={account}
          wrong={wrong}
          onDone={(entered) => {
            password = entered;
            close();
          }}
        />
      ),
      () => {
        openPrompt = null;
        resolve(password);
      },
    );
  });
  return openPrompt;
}

/** Compares the server's copy of a file with the local one. */
export function showSftpCompare(workspace: SftpWorkspace, localPath: string): void {
  showDialog((close) => (
    <SftpCompareDialog workspace={workspace} localPath={localPath} onClose={close} />
  ));
}
