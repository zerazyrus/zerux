import type { EnvironmentId } from "@zerux/contracts/baseSchemas";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { callDaily, failureText } from "../call";
import { useGitStatusKey } from "../git-status-key";
import type { ChangesStatus } from "./change-entries";

const POLL_MS = 5000;

/** The checkout's changes, read again on a timer while shown and whenever something may have changed. */
export function useChangesStatus(environmentId: EnvironmentId, cwd: string, visible: boolean) {
  const [status, setStatus] = useState<ChangesStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const asked = useRef(0);
  const pending = useRef(0);
  const shown = useRef("");
  const statusKey = useGitStatusKey(environmentId, cwd);

  const refresh = async () => {
    const id = ++asked.current;
    pending.current += 1;
    try {
      const next = await callDaily<ChangesStatus>(environmentId, "changes", "status", {
        path: cwd,
      });
      if (asked.current === id) {
        const text = JSON.stringify(next);
        // Most reads bring the same answer back; keeping the old value leaves the rows alone.
        if (text !== shown.current) {
          shown.current = text;
          setStatus(next);
        }
        setError(null);
      }
    } catch (cause) {
      if (asked.current === id) setError(failureText(cause));
    }
    pending.current -= 1;
  };

  const read = useEffectEvent(refresh);

  // oxlint-disable-next-line zerux/no-unreasoned-state-sync -- reads the changes from the server, which other programs change
  useEffect(() => {
    if (!visible) return;
    void read();
    const poll = () => {
      if (document.visibilityState === "visible" && pending.current === 0) void read();
    };
    const onFocus = () => void read();
    const timer = window.setInterval(poll, POLL_MS);
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  }, [environmentId, cwd, visible, statusKey]);

  return { status, error, refresh };
}
