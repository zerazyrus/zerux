# AGENTS.md

<!-- ctx-handoff:begin (managed by the context-handoff skill; edit the index only) -->
## Handoff protocol — every AI (omp, agy, Claude Code, Codex, Cursor…)
Start of session:
1. Read this file, then `agents/STATE.md` (in-flight work). Open other `agents/*.md` only when the index below points there for your task.
2. Trust order: code > this file > `agents/*`. On conflict, verify in code and fix the doc.

Before you stop, when the user switches AI/machine, or says "handoff" / "lưu context":
3. Rewrite `agents/STATE.md`: Goal · Checklist · Current · Next (concrete first step) · Blockers · `Updated:` date, AI, machine.
4. New durable fact (command, convention, decision + why, pitfall symptom → fix) → one bullet (≤2 lines) in the `ctx-pack` block below.
5. This file stays ≤200 lines: move the largest section to `agents/<TOPIC>.md` (decisions → `agents/DECISIONS.md`, pitfalls → `agents/KNOWLEDGE.md`) and leave a one-line pointer in the index.
6. Never write secrets, tokens, passwords, or customer personal data.
7. If the context-handoff skill is installed, run `python3 ~/.agents/skills/context-handoff/scripts/ctx_handoff.py check .` and fix what it reports. Then commit `AGENTS.md agents/` (push only when the user asks).

### Context index
- `agents/STATE.md` — in-flight work (always read)
- `agents/KNOWLEDGE.md` — thiết kế và lý do: giao thức, thread, agent, terminal, git, danh sách đã làm, chưa làm, cố ý không làm, chưa thử thật; đọc khi sửa server hoặc vỏ app
- `agents/DEVICES.md` — kế hoạch dùng Zerux giữa các thiết bị (server riêng, điện thoại, thông báo đẩy, nhiều máy); đọc khi làm phần này
- `agents/DAILY.md` — PMS, `zerux pms`, Source Control, Git Graph, SFTP: cách nối, khác Codezera, chưa thử; đọc khi sửa các phần này
<!-- ctx-handoff:end -->

<!-- ctx-pack:begin (durable project knowledge; edit freely) -->
## Project
- Zerux: app chạy agent AI trên worktree, chat và terminal cạnh nhau. Vỏ Tauri v2 (`app/`), server Rust (`crates/server`), giao diện React (`ui/apps/web`).
- Giao diện nói với server qua WS `/ws`, Effect RPC dạng JSON; hợp đồng ở `ui/packages/contracts`, xuất ra `crates/protocol/schema/rpc.json` (`pnpm --filter @zerux/contracts export:protocol`), test server kiểm mọi phản hồi theo đó.
- Code giao diện có phần của bên thứ ba theo MIT: giữ nguyên `ui/LICENSE` và mục của nó trong `ui/third-party-licenses.config.json`.
- Chạy trên macOS, Windows, Linux: phần riêng từng hệ gom ở `crates/server/src/process.rs`, `os.rs`, `app/src/system/`, `app/src/notifications/`.
- Vỏ mở cửa sổ vào server chạy cùng tiến trình trên cổng loopback; `app/src/bridge.js` dựng `window.desktopBridge` cho giao diện. Lệnh `zerux` là `app/src/cli_main.rs`.
- Dữ liệu người dùng: `~/Library/Application Support/net.thezera.zerux` (`zerux.sqlite`, `settings.json`). Không chạy thử thẳng lên đó.
## Commands
- Máy Mac của anh chỉ để chạy phần mềm (anh chốt 02/01/2027): không cài công cụ build, không build hay test trên đó. Build chạy bằng `releasezera build . [target]`, test bằng `releasezera test . [target]` khi anh yêu cầu (`RELEASING.md`), các lệnh lẻ dưới đây chạy trong máy ảo. Rust, Tauri CLI, cargo-xwin, pnpm, cmake, ninja, ffmpeg đã gỡ khỏi Mac; `scripts/mobile.sh` cần chúng nên chưa chạy được ở đó.
- Test server: `cargo test --workspace`, trong thread Zerux phải chạy `env -u ZERUX_THREAD_ID cargo test --workspace` không thì test `preview` hỏng (agent giả ở `crates/server/tests/fake_*.py`).
- Xem giao diện bằng trình duyệt: `pnpm build` trong `ui/apps/web`, rồi `cargo run -p zerux-server --example serve -- <thư mục dữ liệu>` và mở URL in ra (URL dùng một lần, mở lại phải chạy lại `serve`).
- Bản thử chạy cạnh Zerux đang dùng: `pnpm build` ở `ui/apps/web`, nạp `.build.env`, rồi trong `app/` chạy `cargo tauri build --bundles app --config '{"productName":"Zerux Dev","identifier":"net.thezera.zerux.dev","bundle":{"macOS":{"signingIdentity":"<IDENTITY trong releasezera>"}}}'`, ra `target/release/bundle/macos/Zerux Dev.app`.
- Trong Zerux Dev không bấm Update (tải bản chính thức về thay nó, từ đó mở dữ liệu thật) và không cài lệnh `zerux` (lệnh sẽ trỏ sang bản thử). OMP và đăng nhập Antigravity vẫn dùng chung cả máy. Tắt đúng tiến trình bản thử, không tắt mọi `zerux`.
- Thử giao diện Antigravity không cần `agy` thật: đặt `binaryPath` là `crates/server/tests/fake_acp.py` kèm các biến như test `antigravity_goes_from_one_account_to_another` (`crates/server/tests/acp.rs`).
- Thay app trong Applications: xem Zerux có tiến trình con không (terminal, agent) và hỏi anh trước khi thoát; bản cũ chuyển vào Thùng rác.
- App iPhone (`ui/apps/mobile`, React Native): `scripts/mobile.sh` build và cài; kiểm kiểu `../web/node_modules/.bin/tsc --noEmit -p .`, test `../web/node_modules/.bin/vp test run --project unit --project react` trong thư mục đó.
- Nhập phiên OMP chạy ở app khác: chỉ có ở agent ACP (Settings > agent > Native sessions, `crates/server/src/acp/manage.rs`), agent OMP có sẵn chưa có; phải thêm agent ACP kiểu Local command `omp` với tham số `acp`.
- Bản dịch: `node ui/scripts/i18n-check.ts` báo khi file dịch lệch với mã nguồn.
- Thử phần SFTP/SSH: chạy `serve` với `HOME=/tmp/x` và một `sshd` riêng trên cổng cao; test trình duyệt của giao diện hỏng sẵn 16 bài (Chrome 157), chỉ lo khi số này tăng.
## Conventions
- Repo chỉ mang tên Zerux: không nhắc tên sản phẩm gốc của code giao diện ở code, tài liệu, giao diện hay trang tải; ngoại lệ duy nhất là dòng bản quyền trong giấy phép.
- Commit tiếng Anh dạng `feat(scope): ...`, email `zerazyrus@gmail.com`. Trả lời anh bằng tiếng Việt.
- RAM rảnh: mức đã chốt 290 MB, đo 23/12/2026 là 348 MB khi cửa sổ hiện. Khi chạy không cần Node (Node chỉ để build giao diện).
- Tính năng cần vỏ desktop: giao diện hỏi `hasDesktop("tên")` (`ui/apps/web/src/env.ts`), không dùng `isElectron`. Lệnh Tauri mới phải thêm vào `app/commands.rs` (chung) hoặc `app/commands_{macos,windows,linux}.rs`.
- Kiểm kiểu giao diện: `cd ui/apps/web && pnpm typecheck`; test: `node_modules/.bin/vp test run --project unit`.
- Đổi chữ tiếng Anh trên giao diện thì chạy `pnpm i18n:generate` trong `ui/apps/web` (khoá bản dịch là mã băm của câu), rồi dịch câu mới trong 10 file còn lại của `src/i18n/translations`: lệnh kiểm không báo câu chưa dịch.
- Chạy thử không đụng dữ liệu thật: `ZERUX_DATA_DIR=/tmp/x`; thử cập nhật: `ZERUX_UPDATE_URL` (đặt app ở đường dẫn thật, `/tmp` là symlink nên bị từ chối).
- Giao diện tự ẩn tính năng server không khai báo: làm xong thì thêm tên vào `CAPABILITIES` (`environment.rs`) hoặc `FEATURES` (`methods.rs`).
- Phát hành: theo `RELEASING.md` (chỉ khi anh bảo), bằng releasezera: cấu hình ở `release.toml`, việc chuẩn bị máy build ở `scripts/release-prepare.sh`. Không còn dùng GitHub Actions.
- Khoá ký nằm trên Mac (`~/.tauri`, xem README của releasezera), không đưa vào máy ảo.
- Repo công khai: không ghi tên khách hàng, đồng nghiệp hay máy chủ nội bộ vào code, commit, `agents/`. Dữ liệu test chép từ PMS cũng phải đổi tên người, dự án, ID; soát `git diff origin/main..HEAD` trước khi đẩy. Không dùng runner tự host, không thêm trigger `pull_request_target`. Chỉ đẩy `main`.
- Test `ui/packages/*` (chạy `../../node_modules/.bin/vp test run` trong từng gói) có 9 test hỏng từ trước: shared 8, contracts 1 (client-runtime qua hết). Chỉ lo khi số này tăng.
- Sửa code có `#[cfg(windows)]`: kiểm tại chỗ bằng `cargo xwin check -p zerux-server --all-targets --target x86_64-pc-windows-msvc` (máy mới: `cargo install cargo-xwin`, `brew install ninja`, `rustup component add llvm-tools` rồi đưa `llvm-ar` trong thư mục `bin` của rustlib vào PATH, kèm một bản tên `llvm-lib`).
- `.gitignore` chung của máy bỏ qua `scripts/*` và `CHANGELOG.md`: file mới ở đó phải `git add -f`.
- Cửa sổ Zerux bị app khác che thì ảnh chụp và cây accessibility ra trắng (WebKit ngừng vẽ), không phải lỗi. Xem log WebKit `window occluded` trước khi đi sửa.
- Xem màn chỉ có trong vỏ app bằng Chrome: nạp `app/src/bridge.js` với `__ZERUX_BOOT__` (origin, token từ `serve`) và `__TAURI_INTERNALS__.invoke` giả; Settings phải mở bằng nút bánh răng.
- Viền focus: WebKit coi mọi focus sau khi bấm phím bất kỳ (cả Esc) là `:focus-visible`, và không focus nút khi bấm chuột. Dùng lớp `focus-visible:` / `has-focus-visible:` hoặc `hasKeyboardFocus` (`ui/apps/web/src/lib/keyboardFocus.ts`), không viết `:focus-visible` thô.
<!-- ctx-pack:end -->

<!-- releasezera:begin (written by `releasezera init`: change agents-block.md in the releasezera repo, not here) -->
## Build and release
Installers are built in virtual machines on this Mac by `~/Projects/Labzera/releasezera/releasezera` (below: `releasezera`), not by GitHub Actions. Its `README.md` explains the whole process; `release.toml` here is this app's configuration. The machines build the last commit, not uncommitted changes.

- **Release, only when the user asks for it:** user-facing bullets under `## Unreleased` in `CHANGELOG.md` → `releasezera version . X.Y.Z` (sets the version and commits) → push `main` → `releasezera publish .`. It builds, signs and publishes, without tests and without starting the app. Run it in the background; after a failure, the same command goes on with the targets that are not built yet.
- **Only when the user asks to see or check the app on a system:** `releasezera try . <target>` installs and starts it on a clean system. Look at the screenshot in `dist/shots/` before you say it works. It does not cover signing in, updating from an older version, drivers, or real hardware.
- **Only when the user asks for tests in a machine:** `releasezera test . <target>`.
- **When a run fails,** fix what stops the build and run it again once. If it fails a second time, or only a test fails, stop and report the cause: each run takes many minutes of the user's Mac.
- **One run at a time:** the apps share the machines. Do not run your own commands in them.
- **Signing keys:** all in `~/.tauri` with their passwords, named as in the README of releasezera, and nowhere else. Never print one, commit it or copy it into a virtual machine. Never replace a key that exists: installed apps would refuse every later update.
- **Never** push a `v*` tag by hand.
- **A new build input** (sidecar, private file, tool, system): change `release.toml` in the same commit.
<!-- releasezera:end -->
