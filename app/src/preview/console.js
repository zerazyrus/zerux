// Keeps what the page last wrote to its console, for an agent that asks (`preview_snapshot`).
(() => {
  const MAX_ENTRIES = 50;
  const MAX_CHARS = 1000;
  const entries = [];
  const say = (value) => {
    if (typeof value === "string") return value;
    if (value instanceof Error) return value.stack ? `${value}\n${value.stack}` : String(value);
    try {
      return JSON.stringify(value) ?? String(value);
    } catch {
      return String(value);
    }
  };
  const keep = (level, text, source) => {
    entries.push({ level, text: text.slice(0, MAX_CHARS), timestamp: new Date().toISOString(), ...(source ? { source } : {}) });
    if (entries.length > MAX_ENTRIES) entries.shift();
  };
  for (const level of ["log", "info", "warn", "error"]) {
    const own = console[level];
    console[level] = function (...args) {
      try {
        // Only the first few: a page may log large objects all the time.
        keep(level, args.slice(0, 4).map((arg) => (arg instanceof Node ? arg.nodeName : say(arg))).join(" "));
      } catch {
        // The page's own object refused; its log still goes through.
      }
      return own.apply(this, args);
    };
  }
  addEventListener("error", (event) => {
    if (event.message) keep("error", event.message, `${event.filename}:${event.lineno}`);
  });
  addEventListener("unhandledrejection", (event) => keep("error", `Unhandled rejection: ${say(event.reason)}`));
  Object.defineProperty(window, "__zeruxConsole", { value: () => entries.slice() });
})();
