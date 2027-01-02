// The part of `window.desktopBridge` only macOS has; `bridge.js` calls it.
const installPlatform = ({ invoke, on, zoom, quitMode, appleSpeech }) => {
  // The menu bar takes the shortcuts, so the shell sees ⌘Q first and asks here what it should do.
  on("quit-request")(() => void invoke("quit_mode", { mode: quitMode() }));

  return {
    openSystemSettings: (pane) => invoke("open_system_settings", { pane }),
    checkSystemPermission: (pane) => invoke("system_permission", { pane }),
    pasteAsText: () => invoke("paste_as_text"),
    preview: installPreview({ invoke, on, zoom }),
    ...(appleSpeech && {
      appleSpeech: {
        supportedLocales: () => invoke("speech_locales"),
        prepare: (locale) => invoke("speech_prepare", { locale }),
        transcribe: ({ locale, pcm }) => invoke("speech_transcribe", pcm, { headers: { locale } }),
      },
    }),
  };
};
