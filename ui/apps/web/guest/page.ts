import { getElementContext } from "react-grab/primitives";

import { CONTEXT_REPLY_EVENT, CONTEXT_REQUEST_EVENT } from "./contextEvents.ts";

// Runs in the page's own world: React's fibers cannot be reached from the isolated one.
document.addEventListener(
  CONTEXT_REQUEST_EVENT,
  (event) => {
    const element = event.composedPath()[0];
    if (!(element instanceof Element)) return;
    event.stopImmediatePropagation();
    const id = (event as CustomEvent<string>).detail;
    const reply = (value: unknown) =>
      document.dispatchEvent(
        new CustomEvent(CONTEXT_REPLY_EVENT, { detail: JSON.stringify([id, value]) }),
      );
    void getElementContext(element).then(
      (context) =>
        reply({
          selector: context.selector,
          htmlPreview: context.htmlPreview,
          componentName: context.componentName,
          styles: context.styles,
          stack: context.stack?.map((frame) => ({
            functionName: frame.functionName,
            fileName: frame.fileName,
            lineNumber: frame.lineNumber,
            columnNumber: frame.columnNumber,
          })),
        }),
      () => reply(null),
    );
  },
  true,
);
