# Native dependencies kept as archives

Two libraries carry changes their upstream has not released. Each archive holds the compiled JS, the declarations and the native source; `zeruxBuild` in its `package.json` names the upstream commit it is based on.

- `react-native-screens`: navigation bars and sheets for the current iOS SDK.
- `react-native-enriched-markdown`: streamed Markdown with React blocks, link lists and copying as Markdown.

To replace one, add the new archive under a new name, update its path in `apps/mobile/package.json` and in `allowBuilds` of `ui/pnpm-workspace.yaml`, then run `pnpm install` and build the native app again.
