import { scopedThreadKey } from "@zerux/client-runtime/environment";
import type { ScopedThreadRef } from "@zerux/contracts/environment";
import { create } from "zustand";
import { persist } from "zustand/middleware";

import type { PmsItem } from "./pms-types";

export type PmsTaskLink = Pick<
  PmsItem,
  "kind" | "id" | "number" | "title" | "status" | "projectLabel" | "url" | "hours"
>;

interface PmsLinksState {
  /** The ticket or task each thread was started from. */
  readonly byThread: Readonly<Record<string, PmsTaskLink>>;
  /** The Zerux project last used for each PMS project. */
  readonly projects: Readonly<Record<string, string>>;
  readonly link: (threadRef: ScopedThreadRef, item: PmsTaskLink) => void;
  readonly rememberProject: (pmsProjectId: string | null, projectKey: string) => void;
}

export const usePmsLinks = create<PmsLinksState>()(
  persist(
    (set) => ({
      byThread: {},
      projects: {},
      link: (threadRef, { kind, id, number, title, status, projectLabel, url, hours }) =>
        set((state) => ({
          byThread: {
            ...state.byThread,
            [scopedThreadKey(threadRef)]: {
              kind,
              id,
              number,
              title,
              status,
              projectLabel,
              url,
              hours,
            },
          },
        })),
      rememberProject: (pmsProjectId, projectKey) => {
        if (pmsProjectId !== null) {
          set((state) => ({ projects: { ...state.projects, [pmsProjectId]: projectKey } }));
        }
      },
    }),
    { name: "zerux:pms:links" },
  ),
);

export function usePmsThreadLink(threadRef: ScopedThreadRef): PmsTaskLink | null {
  return usePmsLinks((state) => state.byThread[scopedThreadKey(threadRef)] ?? null);
}
