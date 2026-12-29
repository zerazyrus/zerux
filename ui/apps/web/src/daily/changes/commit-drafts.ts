import { create } from "zustand";

const STORAGE_KEY = "zerux:commit-drafts";

function stored(): Record<string, string> {
  try {
    const drafts: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    return drafts !== null && typeof drafts === "object" ? (drafts as Record<string, string>) : {};
  } catch {
    return {};
  }
}

interface CommitDrafts {
  readonly byCheckout: Record<string, string>;
  readonly write: (checkoutKey: string, message: string) => void;
}

/** The message being written for each checkout, kept until it is committed. */
export const useCommitDrafts = create<CommitDrafts>()((set, get) => ({
  byCheckout: stored(),
  write: (checkoutKey, message) => {
    const { [checkoutKey]: _, ...others } = get().byCheckout;
    const byCheckout = message === "" ? others : { ...others, [checkoutKey]: message };
    localStorage.setItem(STORAGE_KEY, JSON.stringify(byCheckout));
    set({ byCheckout });
  },
}));
