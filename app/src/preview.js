// The in-app browser's half of the desktop bridge (`DesktopPreviewBridge` in
// ui/packages/contracts/src/ipc.ts), plus what Electron's <webview> element did by itself.
// WebKit has no such element: here it only marks a place, and the shell lays the tab's own web view
// over it. That view is above the whole page, so the page's menus and dialogs need holes in it.
const installPreview = ({ invoke, on, zoom }) => {
  const tab = (tabId, action, args) => invoke("preview_tab", { tabId, action: { do: action, ...args } });

  // --- places -------------------------------------------------------------------------------
  const created = new Set();
  /** <webview> element -> { tabId, id, placed, still }. */
  const guests = new Map();
  const ABOVE =
    '[data-slot$="-popup"],[data-browser-surface-overlay] > *,[data-slot="toast-viewport"] > *,' +
    '[data-preview-viewport] > div > [class*="z-50"],.pointer-events-auto[class*="z-[49]"]';
  const DIMS = '[data-slot$="-backdrop"]:not([data-slot="popover-backdrop"])';
  /** Popups move while they open and close; places are read each frame until this time. */
  let settledAt = 0;
  let frame = 0;
  let late = 0;

  const visibleRect = (element) => {
    const rect = element.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 ? rect : null;
  };

  const readPlace = (element) => {
    const wrapper = element.closest("[data-preview-viewport]");
    const clip = wrapper && visibleRect(wrapper);
    const page = visibleRect(element);
    const style = wrapper && getComputedStyle(wrapper);
    const visible =
      !!clip && !!page && style.visibility === "visible" && Number(style.opacity) > 0.5 &&
      clip.right > 0 && clip.left < innerWidth && document.visibilityState === "visible";
    if (!visible) return { visible: false };
    const scaled = (...values) => values.map((value) => Math.round(value * zoom() * 100) / 100);
    const holes = [];
    for (const above of document.querySelectorAll(ABOVE)) {
      const rect = visibleRect(above);
      if (!rect || rect.right <= clip.left || rect.left >= clip.right || rect.bottom <= clip.top || rect.top >= clip.bottom) continue;
      const look = getComputedStyle(above);
      if (look.visibility !== "visible" || look.opacity === "0") continue;
      holes.push(scaled(rect.left - clip.left, rect.top - clip.top, rect.width, rect.height, parseFloat(look.borderTopLeftRadius) || 0));
    }
    return {
      visible: true,
      clip: scaled(clip.left, clip.top, clip.width, clip.height),
      frame: scaled(page.left - clip.left, page.top - clip.top, page.width, page.height),
      scale: Math.round((page.width / element.offsetWidth) * 1000) / 1000 || 1,
      radius: scaled(parseFloat(style.borderTopLeftRadius) || 0)[0],
      holes,
    };
  };

  const HIDDEN = { clip: [0, 0, 0, 0], frame: [0, 0, 0, 0], scale: 1, radius: 0, holes: [], visible: false };

  /** A dialog dims everything below it, which a view above the page cannot do: show a picture. */
  const freeze = (element, guest) => {
    guest.still = "taking";
    void invoke("preview_frame", { tabId: guest.tabId })
      .then((bytes) => URL.createObjectURL(new Blob([bytes], { type: "image/jpeg" })), () => null)
      .then((url) => {
        if (guest.still !== "taking") return url && URL.revokeObjectURL(url);
        guest.still = url ?? "none";
        if (url) element.style.background = `url("${url}") 0 0 / 100% 100%`;
        schedule();
      });
  };
  const thaw = (element, guest) => {
    if (guest.still.startsWith("blob:")) URL.revokeObjectURL(guest.still);
    guest.still = null;
    element.style.background = "";
  };

  const sync = () => {
    cancelAnimationFrame(frame);
    clearTimeout(late);
    frame = 0;
    const present = new Set(document.querySelectorAll("webview[data-preview-tab]"));
    for (const [element, guest] of guests) {
      if (present.has(element)) continue;
      guests.delete(element);
      // A tab remounted in the same frame already has its new view.
      if (![...present].some((other) => other.dataset.previewTab === guest.tabId)) void tab(guest.tabId, "detach");
    }
    const dimmed = [...document.querySelectorAll(DIMS)].some(visibleRect);
    let busy = performance.now() < settledAt;
    for (const element of present) {
      const tabId = element.dataset.previewTab;
      let guest = guests.get(element);
      if (!guest) {
        if (!created.has(tabId)) continue;
        guest = { tabId, id: 0, placed: "", still: null };
        guests.set(element, guest);
        element.tabIndex = -1;
        element.style.outline = "none";
        element.getWebContentsId = () => guest.id;
        void invoke("preview_attach", { tabId, url: element.getAttribute("src"), partition: element.getAttribute("partition") }).then((id) => {
          guest.id = id ?? 0;
          element.dispatchEvent(new Event("did-attach"));
        });
      }
      let place = readPlace(element);
      if (place.visible && dimmed && guest.still === null) freeze(element, guest);
      if (guest.still !== null && !dimmed) thaw(element, guest);
      if (guest.still !== null && guest.still !== "taking") place = { visible: false };
      if (place.holes?.length) busy = true;
      const placed = JSON.stringify(place);
      if (placed === guest.placed) continue;
      guest.placed = placed;
      void tab(tabId, "place", { place: { ...HIDDEN, ...place } });
    }
    if (busy) schedule();
  };
  const schedule = () => {
    if (frame !== 0) return;
    frame = requestAnimationFrame(sync);
    // A window that is covered or closed draws no frames, while agents go on using its tabs.
    late = setTimeout(sync, 250);
  };
  const settle = () => {
    if (guests.size === 0 && created.size === 0) return;
    settledAt = performance.now() + 350;
    schedule();
  };
  addEventListener("DOMContentLoaded", () => {
    new MutationObserver(settle).observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["style", "data-open", "data-preview-rendering"],
    });
  });
  addEventListener("resize", settle);
  addEventListener("scroll", settle, true);
  document.addEventListener("visibilitychange", () => setTimeout(settle));

  // --- the keyboard -------------------------------------------------------------------------
  // Focusing the element hands the keyboard to its view, and focusing anything else takes it back.
  let guestHasKeys = false;
  const { focus } = HTMLElement.prototype;
  HTMLElement.prototype.focus = function (options) {
    focus.call(this, options);
    const guest = guests.get(this);
    if (guest) {
      guestHasKeys = true;
      void tab(guest.tabId, "focus");
    } else if (guestHasKeys && document.activeElement === this) {
      guestHasKeys = false;
      void invoke("preview_blur");
    }
  };
  addEventListener("focus", () => (guestHasKeys = false));
  on("preview-pressed")((tabId) => {
    for (const [element, guest] of guests) {
      if (guest.tabId !== tabId) continue;
      guestHasKeys = true;
      focus.call(element, { preventScroll: true });
      element.dispatchEvent(Object.assign(new Event("ipc-message"), { channel: "preview:pointer-down" }));
    }
  });

  // --- recording ----------------------------------------------------------------------------
  // WebKit cannot capture one view as a stream, so the shell's pictures of it are drawn on a canvas.
  const recordings = new Map();
  let armed = null;
  const record = async (tabId) => {
    const draw = async () => createImageBitmap(new Blob([await invoke("preview_frame", { tabId })], { type: "image/jpeg" }));
    const first = await draw();
    const canvas = Object.assign(document.createElement("canvas"), { width: first.width, height: first.height });
    const context = canvas.getContext("2d", { alpha: false });
    context.drawImage(first, 0, 0);
    let running = true;
    recordings.set(tabId, () => (running = false));
    const run = async () => {
      while (running) {
        const started = performance.now();
        const picture = await draw().catch(() => null);
        if (picture) {
          if (picture.width !== canvas.width || picture.height !== canvas.height) {
            canvas.width = picture.width;
            canvas.height = picture.height;
          }
          context.drawImage(picture, 0, 0);
          picture.close();
        }
        await new Promise((resolve) => setTimeout(resolve, Math.max(0, 33 - (performance.now() - started))));
      }
    };
    return { stream: canvas.captureStream(30), run };
  };
  // On the prototype: WebKit may drop the wrapper of `navigator.mediaDevices` with what is set on it.
  const devices = navigator.mediaDevices ? MediaDevices.prototype : {};
  if (!navigator.mediaDevices) Object.defineProperty(navigator, "mediaDevices", { value: devices, configurable: true });
  Object.defineProperty(devices, "getDisplayMedia", {
    configurable: true,
    value: async () => {
      const recording = armed;
      armed = null;
      if (!recording) throw new DOMException("Nothing to capture", "NotAllowedError");
      void recording.run();
      return recording.stream;
    },
  });
  const recordingOptions = () => {
    let settings = {};
    try {
      settings = JSON.parse(localStorage.getItem("zerux:client-settings:v1")) ?? {};
    } catch {
      // Unreadable settings keep the defaults.
    }
    return {
      showKeyPresses: settings.browserRecordingShowKeyPresses ?? false,
      showMousePresses: settings.browserRecordingShowMousePresses ?? false,
    };
  };

  const partition = (profileId) => `persist:zerux-${profileId ?? "default"}`;
  const nothing = () => Promise.resolve();
  const noSubscription = () => () => {};
  return {
    setForwardedShortcuts: (shortcuts) => invoke("preview_shortcuts", { shortcuts }),
    createTab: async (tabId, defaults) => {
      await tab(tabId, "create", { zoomFactor: defaults?.zoomFactor, colorScheme: defaults?.colorScheme });
      created.add(tabId);
      settle();
    },
    closeTab: async (tabId) => {
      created.delete(tabId);
      recordings.get(tabId)?.();
      await tab(tabId, "close");
    },
    // The view was made for its tab, so there is nothing left to match up.
    registerWebview: nothing,
    navigate: (tabId, url) => tab(tabId, "navigate", { url }),
    goBack: (tabId) => tab(tabId, "back"),
    goForward: (tabId) => tab(tabId, "forward"),
    refresh: (tabId) => tab(tabId, "refresh"),
    stopLoading: (tabId) => tab(tabId, "stop"),
    zoomIn: (tabId) => tab(tabId, "zoomIn"),
    zoomOut: (tabId) => tab(tabId, "zoomOut"),
    resetZoom: (tabId) => tab(tabId, "zoom", { factor: 1 }),
    setZoomFactor: (tabId, factor) => tab(tabId, "zoom", { factor }),
    hardReload: (tabId) => tab(tabId, "hardReload"),
    setColorScheme: (tabId, scheme) => tab(tabId, "colorScheme", { scheme }),
    setAudioMuted: (tabId, muted) => tab(tabId, "muted", { muted }),
    findInPage: (tabId, text, { forward, newSession }) => tab(tabId, "find", { text, forward, newSession }),
    stopFindInPage: (tabId) => tab(tabId, "stopFind"),
    setShown: nothing,
    setCaptureDrawn: nothing,
    openDevTools: (tabId) => tab(tabId, "devTools"),
    clearCookies: (_environment, profileId) => invoke("preview_clear", { partition: partition(profileId), cache: false }),
    clearCache: (_environment, profileId) => invoke("preview_clear", { partition: partition(profileId), cache: true }),
    // `ELSEWHERE` in preview.rs: the thread is on another computer, whose localhost is not this one's.
    getPreviewConfig: (_environment, profileId, elsewhere) =>
      Promise.resolve({ partition: partition(profileId) + (elsewhere ? "|elsewhere" : ""), webPreferences: "", preloadUrl: "zerux:guest" }),
    // Ports of this computer need no tunnel; those of another one cannot be reached yet.
    onTunnelAccessRequest: noSubscription,
    resolveTunnelAccess: nothing,
    forwardPort: () => Promise.reject(new Error("This port cannot be reached from here.")),
    stopPortForward: nothing,
    listPortForwards: () => Promise.resolve([]),
    sharesLoopback: () => Promise.resolve(false),
    onPortForwards: noSubscription,
    listBrowserImportSources: () => invoke("cookie_sources"),
    importBrowserCookies: ({ sourceId, sourceProfileDirectory, targetProfileId }) =>
      invoke("cookie_import", {
        input: { sourceId, sourceProfileDirectory, partition: partition(targetProfileId) },
      }).catch((message) => {
        // The UI reads the reason out of an error's message.
        throw new Error(message);
      }),
    setAnnotationTheme: (theme) => invoke("preview_theme", { theme }),
    setAnnotationSendEnabled: (tabId, enabled) => tab(tabId, "maySend", { enabled }),
    pickElement: (tabId) => invoke("preview_pick", { tabId }),
    cancelPickElement: (tabId) => tab(tabId, "cancelPick"),
    captureScreenshot: (tabId) => invoke("preview_screenshot", { tabId }),
    revealArtifact: (path) => invoke("preview_artifact", { path, use: "reveal" }),
    copyArtifactToClipboard: (path) => invoke("preview_artifact", { path, use: "copy" }),
    readArtifact: async (id, maxBytes) => new Uint8Array(await invoke("preview_read_artifact", { id, maxBytes })),
    pictureInPicture: {
      open: (tabId) => tab(tabId, "openPanel"),
      close: (tabId) => tab(tabId, "closePanel"),
    },
    recording: {
      onInput: on("preview-recording-input"),
      startScreencast: async (tabId) => {
        await tab(tabId, "record", { options: recordingOptions() });
        armed = await record(tabId);
        // The UI's hook for asking for the stream; Electron needed it called from its own side.
        window.__zeruxDesktopPreviewRecordingCapture(tabId);
      },
      stopScreencast: async (tabId) => {
        recordings.get(tabId)?.();
        recordings.delete(tabId);
        await tab(tabId, "record", { options: null });
      },
      save: (tabId, mimeType, data) =>
        invoke("preview_save_recording", data, { headers: { "x-type": mimeType } }).then((saved) => ({ ...saved, tabId })),
    },
    onStateChange: (listener) => on("preview-state")((state) => listener(state.tabId, state)),
    onPointerEvent: noSubscription,
    onOpenLink: on("preview-link"),
    onFindResult: on("preview-found"),
    onRecordRequest: (listener) =>
      on("preview-record")(({ id, tabId, on: start }) => {
        void Promise.resolve()
          .then(() => listener(tabId, start))
          .then((value) => ({ value: value ?? null }), (error) => ({ error: String(error?.message ?? error) }))
          .then((result) => invoke("preview_recorded", { id, result }));
      }),
  };
};
