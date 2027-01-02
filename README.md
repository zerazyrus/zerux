# Zerux

A desktop app for macOS, Windows and Linux that runs AI coding agents (Codex, Claude, Antigravity, OMP and other ACP agents) in chat threads next to terminals, one git worktree per thread.

Download: [latest release](https://github.com/zerazyrus/zerux/releases/latest), for macOS 13.3 or later (Apple Silicon) and Windows 10 or 11 (x64). For Intel Macs and Linux (x64), the last version is [0.6.2](https://github.com/zerazyrus/zerux/releases/tag/v0.6.2).

On Windows and Linux there is no browser inside the app yet; on Windows there is no `zerux` command either.

## Layout

- `app/`: the desktop app (Tauri v2) and the `zerux` command
- `crates/server`: the local server: threads, agents, terminals, git, settings
- `crates/pms`, `crates/pms-cli`: CloudGO PMS and its `zerux pms` commands; `crates/git-graph`: the commit graph; `crates/sftp`: SFTP
- `crates/speech`: the program that turns speech into text and text into speech, run beside the server; `crates/tinyasr`: a copy of the TinyASR recognizer
- `crates/protocol`: the WebSocket protocol between the UI and the server
- `ui/`: the web UI (React), served by the server
- `ui/apps/mobile`: the native iPhone app (React Native)

## Build

Needs Rust, Node, pnpm and `cargo install tauri-cli`; on a Mac also the Command Line Tools 26 or later; on Linux also WebKitGTK 4.1, GTK 3, libayatana-appindicator3, librsvg2, libxdo and OpenSSL with their headers.

```sh
(cd ui && pnpm install && cd apps/web && pnpm build)
cd app && cargo tauri build --no-bundle --features custom-protocol
```

`ZERUX_DATA_DIR=/tmp/x` keeps a test run away from your own data.

Releases: see [RELEASING.md](RELEASING.md).

### iPhone

Needs Xcode with your Apple ID added, `brew install cocoapods`, and the iPhone connected with a cable and Developer Mode on.

```sh
scripts/mobile.sh
```

With a free Apple ID the app opens for 7 days; run the script again after that. It stays paired. The phone's browser works too, without the app: scan the pairing code with the camera.

## Tests

```sh
cargo test --workspace
cd ui/apps/web && node_modules/.bin/vp test run --project unit
cd ui/apps/mobile && ../web/node_modules/.bin/vp test run --project unit --project react
```

## License

[MIT](LICENSE). Parts of `ui/` are third-party code under their own notice, [ui/LICENSE](ui/LICENSE). The app lists every notice under Settings > About.
