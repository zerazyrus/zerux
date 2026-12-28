// The part of `window.desktopBridge` for Windows and Linux; `bridge.js` calls it.
const installPlatform = ({ invoke, on, emit, quitMode }) => {
  installWindowControls({ invoke, on });
  // --- quit ---------------------------------------------------------------------------------
  // As ⌘Q in menu.rs, which sees the keys itself.
  const HOLD_MS = 1200;
  const DOUBLE_PRESS_MS = 500;
  /** The press under way: its mode, and whether it was held long enough. */
  let press = null;
  let lastPress = -Infinity;
  let hintTimer;
  const pressQuit = () => {
    if (press) return;
    const mode = quitMode();
    const now = performance.now();
    if (mode === "direct" || now - lastPress <= DOUBLE_PRESS_MS) return void invoke("quit");
    lastPress = now;
    clearTimeout(hintTimer);
    const held = { mode, armed: false };
    press = held;
    emit("quit-hint", { state: "down", mode });
    if (mode !== "hold") return;
    held.timer = setTimeout(() => {
      // Quits on release, so the repeating key does not reach the next app.
      held.armed = true;
      document.documentElement.style.visibility = "hidden";
    }, HOLD_MS);
  };
  const releaseQuit = () => {
    if (!press) return;
    const { mode, armed, timer } = press;
    press = null;
    clearTimeout(timer);
    if (armed) return void invoke("quit");
    const rest = mode === "double-click" ? DOUBLE_PRESS_MS - (performance.now() - lastPress) : 0;
    hintTimer = setTimeout(() => emit("quit-hint", { state: "up" }), Math.max(0, rest));
  };
  window.addEventListener("blur", releaseQuit);
  window.addEventListener(
    "keyup",
    (event) => {
      if (event.key === "Control" || event.key.toLowerCase() === "q") releaseQuit();
    },
    true,
  );

  // --- shortcuts ----------------------------------------------------------------------------
  // There is no menu bar to hold them. They work in the terminal too, as VS Code's do.
  const CONTROL = {
    "=": () => emit("zoom", 1),
    "+": () => emit("zoom", 1),
    "-": () => emit("zoom", -1),
    0: () => emit("zoom", 0),
    ",": () => emit("menu", "open-settings"),
    q: pressQuit,
  };
  window.addEventListener(
    "keydown",
    (event) => {
      if (event.isComposing || event.altKey || event.metaKey) return;
      if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]")) return;
      const key = event.key.toLowerCase();
      if (key === "f11" && !event.ctrlKey && !event.shiftKey) {
        event.preventDefault();
        event.stopImmediatePropagation();
        if (!event.repeat) void invoke("window_toggle_fullscreen");
        return;
      }
      if (!event.ctrlKey) return;
      // The web view pastes the plain text itself; the UI only has to know beforehand.
      if (key === "v" && event.shiftKey) return emit("menu", "paste-as-text");
      // Some layouts type + with Shift.
      const run = event.shiftKey && key !== "+" ? undefined : CONTROL[key];
      if (!run) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      run();
    },
    true,
  );
  // Ctrl+R searches the history in a terminal, which takes the key first.
  window.addEventListener("keydown", (event) => {
    if (event.defaultPrevented || event.key.toLowerCase() !== "r") return;
    if (!event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) return;
    if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]")) return;
    event.preventDefault();
    location.reload();
  });

  return { pasteAsText: () => Promise.resolve() };
};
