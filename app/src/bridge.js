// Installs `window.desktopBridge`, the contract the UI expects from its desktop shell
// (`DesktopBridge` in ui/packages/contracts/src/ipc.ts), before any page script runs.
// A capability this shell lacks is left out; the UI asks `hasDesktop(name)` before offering it.
// `__ZERUX_BOOT__` is prepended by main.rs, and `installPlatform` comes from system/*.js.
(() => {
  const boot = window.__ZERUX_BOOT__;
  delete window.__ZERUX_BOOT__;
  if (location.origin !== boot.origin) return;
  const invoke = (command, args, options) => window.__TAURI_INTERNALS__.invoke(command, args, options);

  const listeners = new Map();
  const on = (channel) => (listener) => {
    let set = listeners.get(channel);
    if (!set) listeners.set(channel, (set = new Set()));
    set.add(listener);
    return () => set.delete(listener);
  };
  const emit = (channel, payload) => {
    for (const listener of [...(listeners.get(channel) ?? [])]) listener(payload);
  };
  // How the shell reaches the page (`desktop::emit`).
  Object.defineProperty(window, "__zeruxEmit", { value: emit });

  // --- window state -------------------------------------------------------------------------
  let fullscreen = false;
  const setFullscreen = (next) => {
    if (next === fullscreen) return;
    fullscreen = next;
    emit("fullscreen-change", next);
  };
  on("fullscreen")(setFullscreen);
  void invoke("window_fullscreen").then(setFullscreen);

  const ZOOM_KEY = "zerux:zoom";
  let zoom = Number(localStorage.getItem(ZOOM_KEY)) || 1;
  const setZoom = (next) => {
    zoom = Math.min(3, Math.max(0.5, Math.round(next * 10) / 10));
    localStorage.setItem(ZOOM_KEY, String(zoom));
    void invoke("window_zoom", { factor: zoom });
  };
  if (zoom !== 1) setZoom(zoom);
  on("zoom")((direction) => setZoom(direction === 0 ? 1 : zoom + direction * 0.1));

  // Web views ignore `app-region: drag`, so the title bar strips the UI marks move the window here.
  const NO_DRAG =
    'button,input,textarea,select,a,[contenteditable="true"],[role="button"],[role="tab"],' +
    '[role="separator"],[data-drag-region-clipped-no-drag],[class*="app-region:no-drag"]';
  document.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || event.defaultPrevented || fullscreen) return;
    const target = event.target instanceof Element ? event.target : null;
    if (!target?.closest('.drag-region,[class*="app-region:drag"]') || target.closest(NO_DRAG)) return;
    event.preventDefault();
    void invoke(event.detail === 2 ? "window_toggle_maximize" : "window_drag");
  });

  // --- dropped files ------------------------------------------------------------------------
  // The page is not told a dropped file's path; the shell sees the drag itself. Not on Windows,
  // where only the web view hears of it: there a path stays unknown.
  let dragged = new Map();
  let droppedAt = 0;
  window.addEventListener(
    "dragenter",
    (event) => {
      if (boot.platform === "win32" || event.relatedTarget !== null || !event.dataTransfer?.types.includes("Files")) return;
      dragged = new Map();
      void invoke("dragged_paths").then((paths) => {
        for (const path of paths) {
          const name = path.replace(/\/+$/, "").split("/").pop().normalize("NFC");
          // Two dragged files of one name cannot be told apart.
          dragged.set(name, dragged.has(name) ? "" : path);
        }
      });
    },
    true,
  );
  window.addEventListener("drop", () => (droppedAt = performance.now()), true);
  const getPathForFile = (file) =>
    performance.now() - droppedAt < 2000 ? (dragged.get(file.name.normalize("NFC")) ?? "") : "";

  // --- notifications ------------------------------------------------------------------------
  // The web view's own Notification is missing or asks each time; this one posts through the system.
  const shown = new Map();
  class DesktopNotification extends EventTarget {
    static permission = "default";
    static async requestPermission() {
      DesktopNotification.permission = await invoke("notification_permission", { ask: true });
      return DesktopNotification.permission;
    }
    constructor(title, { body = "", tag = crypto.randomUUID() } = {}) {
      super();
      Object.assign(this, { title, body, tag });
      shown.set(tag, this);
      void invoke("notification_show", { tag, title, body });
    }
    close() {
      if (shown.get(this.tag) !== this) return;
      shown.delete(this.tag);
      void invoke("notification_close", { tag: this.tag });
    }
  }
  Object.defineProperty(window, "Notification", { value: DesktopNotification, configurable: true, writable: true });
  void invoke("notification_permission", { ask: false }).then((state) => {
    DesktopNotification.permission = state;
  });
  on("notification-click")((tag) => shown.get(tag)?.dispatchEvent(new Event("click")));

  // --- quit ---------------------------------------------------------------------------------
  // The UI keeps its settings in web storage.
  const quitMode = () => {
    try {
      const saved = JSON.parse(localStorage.getItem("zerux:client-settings:v1"))?.confirmQuit;
      if (saved === false || saved === "direct") return "direct";
      if (saved === "double-click") return saved;
    } catch {
      // Unreadable settings keep the default.
    }
    return "hold";
  };

  // A page that just loaded takes no folders until the UI says so.
  void invoke("activation_ready", { ready: false });

  // The UI shows the message of an Error; a command fails with bare text.
  const call = (command, args) =>
    invoke(command, args).catch((error) => {
      throw new Error(String(error));
    });
  const cliAction = (command) => () => call(command);

  const noSubscription = () => () => {};
  const resolved = (value) => () => Promise.resolve(value);
  window.desktopBridge = {
    getAppBranding: () => null,
    getClientPlatform: () => boot.platform,
    getSystemLocale: () => boot.locale,
    getPreferredSystemLanguages: () => boot.languages ?? navigator.languages,
    getPathForFile,

    getLocalEnvironmentBootstraps: () => [
      {
        id: "primary",
        label: "This computer",
        httpBaseUrl: boot.origin,
        wsBaseUrl: boot.origin.replace(/^http/, "ws"),
        bootstrapToken: boot.token,
      },
    ],
    getLocalEnvironmentEnabled: () => true,
    // The server runs in this process and signs the page in with a cookie.
    getLocalEnvironmentBearerToken: resolved(null),
    getServerExposureState: () => invoke("remote_state"),
    setTailscaleServeEnabled: ({ enabled }) =>
      call("remote_set", { enabled }),
    ownServer: {
      getState: () => invoke("own_server_state"),
      set: (input) => call("own_server_set", input),
    },
    account: {
      getState: () => invoke("account_state"),
      onState: on("account"),
      signIn: (address) => call("account_sign_in", { address }),
      cancelSignIn: () => call("account_cancel_sign_in"),
      signOut: () => call("account_sign_out"),
      setReachable: (reachable) => call("account_set_reachable", { reachable }),
      connect: (id) => call("account_connect", { id }),
      remove: (id) => call("account_remove", { id }),
    },
    getConnectionCatalog: () => invoke("connections_get"),
    setConnectionCatalog: (document) => call("connections_set", { document }),
    getAdvertisedEndpoints: resolved([]),
    getWslState: resolved({
      enabled: false,
      distro: null,
      available: false,
      wslOnly: false,
      distros: [],
      preflightError: null,
    }),

    revealWindow: () => invoke("window_reveal"),
    setNotificationBadge: ({ count, image }) => invoke("window_badge", { count, image }),
    onNotificationBadgeClear: noSubscription,
    onSystemResume: noSubscription,
    onTrackpadScrollBegin: noSubscription,
    onTrackpadScrollEnd: noSubscription,
    onSshPasswordPrompt: noSubscription,
    onSshPasswordPromptSettled: noSubscription,
    cancelProviderAuthCallback: resolved(undefined),
    getWindowFullscreenState: () => fullscreen,
    onWindowFullscreenStateChange: on("fullscreen-change"),
    getWindowZoomFactor: () => zoom,
    setTheme: (theme) => invoke("window_theme", { theme }),
    onMenuAction: on("menu"),
    onQuitShortcut: on("quit-hint"),

    pickFolder: (options) => invoke("pick_folder", { initialPath: options?.initialPath ?? null }),
    pickProjectFavicon: (initialPath) => invoke("pick_image", { initialPath: initialPath ?? null }),
    openExternal: (url) => invoke("open_external", { url }),
    writeClipboardPng: (png) => invoke("write_clipboard_png", png),
    // The reply is the status (u16), the MIME type's length (u16), the type, then the body.
    readMedia: async (url) => {
      const reply = await invoke("read_media", { url });
      const view = new DataView(reply);
      const body = 4 + view.getUint16(2);
      return {
        status: view.getUint16(0),
        mimeType: new TextDecoder().decode(new Uint8Array(reply, 4, body - 4)),
        data: new Uint8Array(reply, body),
      };
    },

    getUpdateState: () => invoke("update_state"),
    checkForUpdate: () => invoke("update_check"),
    downloadUpdate: () => invoke("update_download"),
    installUpdate: (expectedVersion) => invoke("update_install", { expectedVersion: expectedVersion ?? null }),
    onUpdateState: on("update"),

    // Folders opened from outside: the `zerux` command, the Dock icon, Finder.
    appActivation: {
      setReady: (ready) => invoke("activation_ready", { ready }),
      complete: (response) => invoke("activation_complete", { response }),
      onRequest: on("open-folder"),
    },
    ...(boot.command && {
      cliCommand: {
        getState: () => invoke("cli_state"),
        install: cliAction("cli_install"),
        uninstall: cliAction("cli_uninstall"),
        addToPath: cliAction("cli_add_to_path"),
      },
    }),

    ...installPlatform({ invoke, on, emit, zoom: () => zoom, quitMode, appleSpeech: boot.appleSpeech }),
  };
})();
