// The part of `window.desktopBridge` only macOS has; `bridge.js` calls it.
const installPlatform = ({ invoke, on, zoom, quitMode }) => {
  // The menu bar takes the shortcuts, so the shell sees ⌘Q first and asks here what it should do.
  on("quit-request")(() => void invoke("quit_mode", { mode: quitMode() }));

  return {
    // Full Disk Access is the only pane and permission the UI knows.
    openSystemSettings: () => invoke("open_system_settings"),
    checkSystemPermission: () => invoke("full_disk_access"),
    pasteAsText: () => invoke("paste_as_text"),
    preview: installPreview({ invoke, on, zoom }),
  };
};
