# Zerux

A macOS app that runs AI coding agents (Codex, Claude, Antigravity, OMP and other ACP agents) in chat threads next to terminals, one git worktree per thread.

Download: [latest release](https://github.com/zerazyrus/zerux/releases/latest), for macOS 13.3 or later on Apple Silicon.

## Layout

- `app/`: the desktop app (Tauri v2) and the `zerux` command
- `crates/server`: the local server: threads, agents, terminals, git, settings
- `crates/protocol`: the WebSocket protocol between the UI and the server
- `ui/`: the web UI (React), served by the server

## Build

Needs Rust, Node, pnpm and `cargo install tauri-cli`.

```sh
(cd ui && pnpm install && cd apps/web && pnpm build)
cd app && cargo tauri build --no-bundle --features custom-protocol
```

`ZERUX_DATA_DIR=/tmp/x` keeps a test run away from your own data.

## Tests

```sh
cargo test --workspace
cd ui/apps/web && node_modules/.bin/vp test run --project unit
```

## License

[MIT](LICENSE). Parts of `ui/` are third-party code under their own notice, [ui/LICENSE](ui/LICENSE). The app lists every notice under Settings > About.
