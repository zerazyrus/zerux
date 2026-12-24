import { CONTEXT_REPLY_EVENT, CONTEXT_REQUEST_EVENT } from "./contextEvents.ts";

interface ElementContext {
  readonly selector: string | null;
  readonly htmlPreview: string;
  readonly componentName: string | null;
  readonly styles: string;
  readonly stack?: ReadonlyArray<{
    readonly functionName?: string;
    readonly fileName?: string;
    readonly lineNumber?: number;
    readonly columnNumber?: number;
  }>;
}

/** Asks `page.ts`, in the page's world, about an element. The answer is page-controlled data. */
export const pageWorld = {
  elementContext: (element: Element): Promise<ElementContext> =>
    new Promise((resolve, reject) => {
      const id = crypto.getRandomValues(new Uint32Array(2)).join("-");
      const onReply = (event: Event) => {
        const { detail } = event as CustomEvent<unknown>;
        if (typeof detail !== "string") return;
        const [replyId, context] = JSON.parse(detail) as [string, ElementContext | null];
        if (replyId !== id) return;
        document.removeEventListener(CONTEXT_REPLY_EVENT, onReply);
        if (context) resolve(context);
        else reject(new Error("The page could not describe this element."));
      };
      document.addEventListener(CONTEXT_REPLY_EVENT, onReply);
      element.dispatchEvent(
        new CustomEvent(CONTEXT_REQUEST_EVENT, { bubbles: true, composed: true, detail: id }),
      );
    }),
};
