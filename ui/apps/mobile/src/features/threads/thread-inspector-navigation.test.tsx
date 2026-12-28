import * as NodeModule from "node:module";
import * as React from "react";
import { act, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  dispatch: (_action: unknown) => {},
  getState: (): unknown => undefined,
  getRoute: (): unknown => undefined,
}));

vi.mock("react-native", () => ({ Platform: { OS: "ios" } }));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useWorkspacePaneState: () => ({ fileInspector: { supported: true } }),
}));
vi.mock("@react-navigation/native", async () => {
  const { createRequire } = await import("node:module");
  const requireNavigation = createRequire(
    createRequire(import.meta.url).resolve("@react-navigation/native/package.json"),
  );
  return {
    StackActions: requireNavigation("@react-navigation/routers").StackActions,
    useNavigation: () => ({ dispatch: harness.dispatch, getState: harness.getState }),
    useRoute: () => harness.getRoute(),
  };
});

import {
  fileReturnToThread,
  useOpenThreadInspector,
  useReturnToThread,
} from "./thread-inspector-navigation";

const requireNavigation = NodeModule.createRequire(
  NodeModule.createRequire(import.meta.url).resolve("@react-navigation/native/package.json"),
);
const { StackRouter, StackActions } = requireNavigation("@react-navigation/routers") as {
  StackRouter: typeof import("@react-navigation/native").StackRouter;
  StackActions: typeof import("@react-navigation/native").StackActions;
};

function setup(fromAgents: boolean) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const router = StackRouter({});
  const options = {
    routeNames: [
      "Home",
      "Thread",
      "ThreadFile",
      "ThreadAgents",
      "ThreadInspectorFullscreen",
      "ThreadReview",
      "GitConfirm",
    ],
    routeParamList: {},
    routeGetIdList: {},
  };
  let state = router.getInitialState(options);
  const dispatch = (action: Parameters<typeof router.getStateForAction>[1]) => {
    const next = router.getStateForAction(state, action, options);
    if (!next) throw new Error(`Rejected ${action.type}`);
    state = router.getRehydratedState(next, options);
  };
  harness.dispatch = (action) => dispatch(action as Parameters<typeof dispatch>[0]);
  harness.getState = () => state;
  harness.getRoute = () => state.routes.at(-1);
  const source = { environmentId: "remote-environment", threadId: "parent" };
  dispatch(StackActions.push("Thread", { ...source, prompt: "retained prompt" }));
  const parentKey = state.routes.at(-1)!.key;
  if (fromAgents) dispatch(StackActions.push("ThreadAgents", source));
  let openInspector: ReturnType<typeof useOpenThreadInspector>;
  let returnToThread: ReturnType<typeof useReturnToThread>;
  function Probe() {
    const open = useOpenThreadInspector();
    const returnTo = useReturnToThread();
    useLayoutEffect(() => {
      openInspector = open;
      returnToThread = returnTo;
    });
    return null;
  }
  const root = createRoot(document.createElement("div"));
  act(() => root.render(<Probe />));
  return {
    source,
    parentKey,
    dispatch,
    get state() {
      return state;
    },
    open(target: Parameters<typeof openInspector>[1], from = source) {
      let opened = false;
      act(() => {
        opened = openInspector(from, target);
      });
      return opened;
    },
    returnTo(thread: Parameters<typeof returnToThread>[0]) {
      act(() => returnToThread(thread));
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
    },
  };
}

it("opens a subagent from the Agents sheet without replacing the parent thread", () => {
  using screen = setup(true);
  const inspector = {
    type: "thread",
    environmentId: screen.source.environmentId,
    threadId: "child",
  } as const;
  screen.open(inspector);
  expect(screen.state.routes.map((route) => route.name)).toEqual(["Home", "Thread"]);
  expect(screen.state.routes.at(-1)).toMatchObject({
    key: screen.parentKey,
    params: { ...screen.source, prompt: "retained prompt", inspector },
  });
  screen.dispatch(StackActions.push("ThreadInspectorFullscreen", inspector));
  screen.dispatch(StackActions.pop());
  expect(screen.state.routes.at(-1)).toMatchObject({
    key: screen.parentKey,
    params: { ...screen.source, inspector },
  });
});

it.each(["main chat", "parent chat", "delegate"])(
  "returns from a file opened in the %s to the original chat in one action",
  (origin) => {
    using screen = setup(false);
    const child = { ...screen.source, threadId: "child" };
    if (origin !== "main chat") expect(screen.open({ type: "thread", ...child })).toBe(true);
    const thread = origin === "delegate" ? child : screen.source;
    const before = screen.state;
    const paths = origin === "delegate" ? [["docs"], ["docs", "README.md"]] : [["README.md"]];
    for (const path of paths) {
      screen.dispatch(StackActions.push("ThreadFile", { ...thread, path }));
    }
    const { action, revealInspector } = fileReturnToThread(screen.state, thread);
    expect(revealInspector).toBe(origin === "delegate");
    // The text-selection guard swallows POP, so Return to chat must not be one.
    expect(action.type).toBe("POP_TO");
    screen.dispatch(action);
    expect(screen.state.routes).toEqual(before.routes);
    expect(screen.state.index).toBe(before.index);
  },
);

it.each(["other environment", "maximized delegate"])(
  "keeps the existing return-to-chat behavior for a file from the %s",
  (origin) => {
    using screen = setup(false);
    const child = { ...screen.source, threadId: "child" };
    expect(screen.open({ type: "thread", ...child })).toBe(true);
    if (origin === "maximized delegate") {
      screen.dispatch(StackActions.push("ThreadInspectorFullscreen", child));
    }
    const thread = origin === "other environment" ? { ...child, environmentId: "other" } : child;
    const before = screen.state.routes;
    screen.dispatch(StackActions.push("ThreadFile", { ...thread, path: ["README.md"] }));
    screen.dispatch(fileReturnToThread(screen.state, thread).action);
    expect(screen.state.routes.slice(0, -1)).toEqual(before);
    expect(screen.state.routes.at(-1)).toMatchObject({ name: "Thread", params: thread });
  },
);

it.each([{ confirmFrom: "parent", routes: ["Home", "Thread"] }])(
  "returns from a Git confirmation to the $confirmFrom thread without replacing another",
  ({ confirmFrom, routes }) => {
    using screen = setup(false);
    const inspector = { type: "thread", ...screen.source, threadId: "child" } as const;
    screen.open(inspector);
    const thread = { ...screen.source, threadId: confirmFrom };
    if (confirmFrom !== "parent") screen.dispatch(StackActions.push("ThreadReview", thread));
    screen.dispatch(StackActions.push("GitConfirm", thread));
    screen.returnTo(thread);
    expect(screen.state.routes.map((route) => route.name)).toEqual(routes);
    expect(screen.state.routes[1]).toMatchObject({
      key: screen.parentKey,
      params: { ...screen.source, prompt: "retained prompt", inspector },
    });
    expect(screen.state.routes.at(-1)?.params).toMatchObject(thread);
  },
);
