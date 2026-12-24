/**
 * The guest's end of the line to the desktop shell (`app/src/preview.rs`), shaped as the
 * `ipcRenderer` Zerux's preload was written against. Runs in the shell's own content world, where the
 * page can reach neither the message handler nor these listeners.
 */
type Listener = (event: null, ...args: Array<never>) => void;

declare global {
  interface Window {
    readonly webkit: {
      readonly messageHandlers: {
        readonly zerux: { readonly postMessage: (message: string) => void };
      };
    };
    __zeruxReceive?: (channel: string, ...args: ReadonlyArray<unknown>) => void;
  }
}

const listeners = new Map<string, Set<Listener>>();

const send = (channel: string, ...args: ReadonlyArray<unknown>): void =>
  window.webkit.messageHandlers.zerux.postMessage(JSON.stringify({ channel, args }));

export const ipcRenderer = {
  on(channel: string, listener: Listener): void {
    const set = listeners.get(channel) ?? new Set();
    listeners.set(channel, set.add(listener));
  },
  off(channel: string, listener: Listener): void {
    listeners.get(channel)?.delete(listener);
  },
  send,
  sendToHost: send,
};

window.__zeruxReceive = (channel, ...args) => {
  for (const listener of [...(listeners.get(channel) ?? [])])
    listener(null, ...(args as Array<never>));
};
