import { create } from "zustand";
import { pms } from "./pms-api";
import type {
  PmsAccountInput,
  PmsItem,
  PmsItemKind,
  PmsStatus,
  PmsStatusOption,
  PmsUser,
} from "./pms-types";

export { failureText as pmsErrorText } from "../call";

/** Local calendar day as PMS stores it (YYYY-MM-DD). */
export function pmsToday(): string {
  const now = new Date();
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/** 7.75 → "7h45", 8 → "8h". */
export function pmsFormatHours(hours: number): string {
  const totalMinutes = Math.round(hours * 60);
  const h = Math.floor(totalMinutes / 60);
  const m = totalMinutes % 60;
  return m === 0 ? `${h}h` : `${h}h${String(m).padStart(2, "0")}`;
}

const VIEW_OTHERS_KEY = "zerux:pms:viewOthers";
/** `viewAs` value showing every employee's work. */
export const PMS_ALL_EMPLOYEES = "all";

/** A choice saved in localStorage, or the fallback when it is absent or no longer offered. */
export function storedChoice<T extends string>(key: string, choices: readonly T[], fallback: T): T {
  const saved = localStorage.getItem(key);
  return choices.find((choice) => choice === saved) ?? fallback;
}

export type PmsListView = "queue" | PmsItemKind | "report";
/** What another surface asks the PMS page to show once it is open. */
export type PmsOpenRequest = { view?: PmsListView; item?: PmsItem };

type PmsStore = {
  status: PmsStatus | null;
  loadingStatus: boolean;
  statusOptions: Partial<Record<PmsItemKind, PmsStatusOption[]>>;
  todayHours: number | null;
  /** PMS users for the missing-field form, loaded once. */
  users: PmsUser[] | null;
  loadUsers: () => Promise<void>;
  /** Settings switch: the lists offer other employees' work, not only the user's. */
  viewOthers: boolean;
  setViewOthers: (enabled: boolean) => void;
  /** Whose work the lists show: empty is the user, an employee id, or `PMS_ALL_EMPLOYEES`. */
  viewAs: string;
  setViewAs: (viewAs: string) => void;
  openRequest: PmsOpenRequest | null;
  setOpenRequest: (request: PmsOpenRequest | null) => void;
  loadStatus: () => Promise<void>;
  connect: (input: PmsAccountInput) => Promise<void>;
  connectFromSkillConfig: () => Promise<void>;
  disconnect: () => Promise<void>;
  loadStatusOptions: (kind: PmsItemKind) => Promise<void>;
  refreshTodayHours: () => Promise<void>;
};

export const usePmsStore = create<PmsStore>()((set, get) => ({
  status: null,
  loadingStatus: false,
  statusOptions: {},
  todayHours: null,
  users: null,
  loadUsers: async () => {
    if (!get().users) {
      set({ users: await pms.users() });
    }
  },
  viewOthers: localStorage.getItem(VIEW_OTHERS_KEY) === "1",
  setViewOthers: (enabled) => {
    localStorage.setItem(VIEW_OTHERS_KEY, enabled ? "1" : "0");
    set(enabled ? { viewOthers: true } : { viewOthers: false, viewAs: "" });
  },
  viewAs: "",
  setViewAs: (viewAs) => set({ viewAs }),
  openRequest: null,
  setOpenRequest: (request) => set({ openRequest: request }),
  loadStatus: async () => {
    if (get().loadingStatus) {
      return;
    }
    set({ loadingStatus: true });
    try {
      set({ status: await pms.getStatus() });
    } finally {
      set({ loadingStatus: false });
    }
  },
  connect: async (input) => {
    set({
      status: await pms.connect(input),
      statusOptions: {},
      viewAs: "",
    });
  },
  connectFromSkillConfig: async () => {
    set({
      status: await pms.connectFromSkillConfig(),
      statusOptions: {},
      viewAs: "",
    });
  },
  disconnect: async () => {
    set({
      status: await pms.disconnect(),
      statusOptions: {},
      todayHours: null,
      viewAs: "",
    });
  },
  loadStatusOptions: async (kind) => {
    if (get().statusOptions[kind]) {
      return;
    }
    const options = await pms.statusOptions(kind);
    set((s) => ({ statusOptions: { ...s.statusOptions, [kind]: options } }));
  },
  refreshTodayHours: async () => {
    set({ todayHours: await pms.loggedHours(pmsToday()) });
  },
}));
