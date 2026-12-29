import { toastManager } from "~/components/ui/toast";

interface ToastOptions {
  readonly id?: string;
  readonly description?: string | undefined;
  readonly duration?: number;
  readonly action?: { readonly label: string; readonly onClick: () => void };
}

type ToastType = "success" | "error" | "warning" | "info" | "loading";

function add(type: ToastType, title: string, options: ToastOptions = {}): string {
  const { id, description, duration, action } = options;
  return toastManager.add({
    type,
    title,
    ...(id === undefined ? {} : { id }),
    ...(description === undefined ? {} : { description }),
    ...(duration === undefined ? {} : { timeout: duration === Infinity ? 0 : duration }),
    ...(action ? { actionProps: { children: action.label, onClick: action.onClick } } : {}),
  });
}

export const toast = {
  success: (title: string, options?: ToastOptions) => add("success", title, options),
  error: (title: string, options?: ToastOptions) => add("error", title, options),
  warning: (title: string, options?: ToastOptions) => add("warning", title, options),
  info: (title: string, options?: ToastOptions) => add("info", title, options),
  loading: (title: string, options?: ToastOptions) => add("loading", title, options),
  dismiss: (id: string) => toastManager.close(id),
};
