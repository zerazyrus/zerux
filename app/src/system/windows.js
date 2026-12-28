// The window has no title bar here (`dress` in windows.rs): the page's header takes its place, and
// this draws the buttons over it. They are the shell's, so a page that fails to load can be closed.
const installWindowControls = ({ invoke, on }) => {
  const BUTTON_WIDTH = 46;
  // The height of the page's header, `--workspace-topbar-height`.
  const HEIGHT = 52;
  const MAXIMIZE = "M.5.5h9v9h-9z";
  const RESTORE = "M2.5 2.5v-2h7v7h-2M.5 2.5h7v7h-7z";
  const BUTTONS = [
    { command: "window_minimize", label: "Minimize", path: "M0 5.5h10" },
    { command: "window_toggle_maximize", label: "Maximize", path: MAXIMIZE },
    { command: "window_close", label: "Close", path: "M.5.5l9 9M9.5.5l-9 9" },
  ];
  const width = BUTTON_WIDTH * BUTTONS.length;

  // --- what the page lays its header out by -------------------------------------------------
  // The standard interface, which this web view does not offer an app.
  const overlay = Object.assign(new EventTarget(), {
    visible: true,
    getTitlebarAreaRect: () => new DOMRect(0, 0, overlay.visible ? innerWidth - width : 0, overlay.visible ? HEIGHT : 0),
  });
  Object.defineProperty(navigator, "windowControlsOverlay", { value: overlay, configurable: true });
  const geometryChanged = () => overlay.dispatchEvent(new Event("geometrychange"));

  // --- the buttons --------------------------------------------------------------------------
  const host = document.createElement("div");
  const root = host.attachShadow({ mode: "open" });
  const style = new CSSStyleSheet();
  // `no-drag`: the web view hands presses on the page's drag strips to the system, buttons over them too.
  style.replaceSync(`
    :host { -webkit-app-region: no-drag; position: fixed; top: 0; right: 0; z-index: 2147483647; display: flex; color: var(--foreground, CanvasText); }
    :host([hidden]) { display: none; }
    button { display: grid; place-items: center; width: ${BUTTON_WIDTH}px; height: ${HEIGHT}px; margin: 0; padding: 0; border: 0; background: none; color: inherit; }
    button:hover { background: color-mix(in srgb, currentColor 10%, transparent); }
    button:active { background: color-mix(in srgb, currentColor 16%, transparent); }
    button[data-command="window_close"]:hover { background: #c42b1c; color: #fff; }
    button[data-command="window_close"]:active { background: #b3271a; color: #fff; }
    svg { width: 10px; height: 10px; overflow: visible; fill: none; stroke: currentColor; }
  `);
  root.adoptedStyleSheets = [style];
  for (const { command, label, path } of BUTTONS) {
    const button = document.createElement("button");
    button.type = "button";
    button.tabIndex = -1;
    button.dataset.command = command;
    button.ariaLabel = label;
    const icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    icon.setAttribute("viewBox", "0 0 10 10");
    icon.append(document.createElementNS("http://www.w3.org/2000/svg", "path"));
    icon.firstChild.setAttribute("d", path);
    button.append(icon);
    root.append(button);
  }

  // The page never hears of these presses: they are no click outside its open dialog, and take no
  // focus from it.
  for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click", "dblclick", "auxclick", "contextmenu"]) {
    window.addEventListener(
      type,
      (event) => {
        if (event.target !== host) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (type !== "click") return;
        const button = event.composedPath().find((node) => node instanceof HTMLButtonElement);
        if (button) void invoke(button.dataset.command);
      },
      true,
    );
  }

  const maximize = root.querySelector('[data-command="window_toggle_maximize"]');
  const showMaximized = (maximized) => {
    maximize.ariaLabel = maximized ? "Restore" : "Maximize";
    maximize.querySelector("path").setAttribute("d", maximized ? RESTORE : MAXIMIZE);
  };
  const syncMaximized = () => void invoke("window_maximized").then(showMaximized);
  syncMaximized();
  window.addEventListener("resize", () => {
    syncMaximized();
    geometryChanged();
  });
  on("fullscreen-change")((fullscreen) => {
    overlay.visible = !fullscreen;
    host.hidden = fullscreen;
    geometryChanged();
  });

  // The document is still empty when this runs.
  document.addEventListener(
    "readystatechange",
    () => {
      document.documentElement.style.setProperty("--window-controls-width", `${width}px`);
      document.documentElement.append(host);
    },
    { once: true },
  );
};
