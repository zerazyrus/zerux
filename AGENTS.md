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
- Test server: `cargo test --workspace` (agent giả ở `crates/server/tests/fake_*.py`). Build app ký sẵn tại chỗ: `scripts/release.sh`, ra `target/release/bundle/macos/`.
- Xem giao diện bằng trình duyệt: `pnpm build` trong `ui/apps/web`, rồi `cargo run -p zerux-server --example serve -- <thư mục dữ liệu>` và mở URL in ra (URL dùng một lần, mở lại phải chạy lại `serve`).
- Bản dịch: `node ui/scripts/i18n-check.ts` báo khi file dịch lệch với mã nguồn.
## Conventions
- Repo chỉ mang tên Zerux: không nhắc tên sản phẩm gốc của code giao diện ở code, tài liệu, giao diện hay trang tải; ngoại lệ duy nhất là dòng bản quyền trong giấy phép.
- Commit tiếng Anh dạng `feat(scope): ...`, email `zerazyrus@gmail.com`. Trả lời anh bằng tiếng Việt.
- RAM rảnh: mức đã chốt 290 MB, đo 23/12/2026 là 348 MB khi cửa sổ hiện. Khi chạy không cần Node (Node chỉ để build giao diện).
- Tính năng cần vỏ desktop: giao diện hỏi `hasDesktop("tên")` (`ui/apps/web/src/env.ts`), không dùng `isElectron`. Lệnh Tauri mới phải thêm vào `app/commands.rs` (chung) hoặc `app/commands_{macos,windows,linux}.rs`.
- Kiểm kiểu giao diện: `cd ui/apps/web && pnpm typecheck`; test: `node_modules/.bin/vp test run --project unit`.
- Đổi chữ tiếng Anh trên giao diện thì chạy `pnpm i18n:generate` trong `ui/apps/web` (khoá bản dịch là mã băm của câu).
- Chạy thử không đụng dữ liệu thật: `ZERUX_DATA_DIR=/tmp/x`; thử cập nhật: `ZERUX_UPDATE_URL` (đặt app ở đường dẫn thật, `/tmp` là symlink nên bị từ chối).
- Giao diện tự ẩn tính năng server không khai báo: làm xong thì thêm tên vào `CAPABILITIES` (`environment.rs`) hoặc `FEATURES` (`methods.rs`).
- Phát hành: tăng số bản (`Cargo.toml`, `ui/apps/web/package.json`), ghi `CHANGELOG.md`, commit, rồi `scripts/release.sh --publish` (chỉ khi anh bảo): đẩy tag, máy GitHub build cả ba hệ, job `publish` ký và đăng vào Releases của repo này. Build thử: đẩy nhánh `trial/x`.
- Khoá ký ở environment `release` trên GitHub (chỉ tag `v*` và `trial/*` đọc được), chỉ job `publish` dùng; job này không được biên dịch hay cài gói của dự án. Chứng chỉ Mac hết hạn 24/11/2027: gia hạn thì nạp lại `MACOS_CERTIFICATE`.
- Repo công khai: không ghi tên khách hàng, đồng nghiệp hay máy chủ nội bộ vào code, commit, `agents/`. Không dùng runner tự host, không thêm trigger `pull_request_target`. Chỉ đẩy `main`, tag phát hành và `trial/*`.
- Test `ui/packages/*` (chạy `../../node_modules/.bin/vp test run` trong từng gói) có 12 test và file `threadFeed.test.ts` hỏng từ trước: client-runtime 3, shared 8, contracts 1. Chỉ lo khi số này tăng.
- Sửa code có `#[cfg(windows)]`: kiểm tại chỗ bằng `cargo xwin check -p zerux-server --all-targets --target x86_64-pc-windows-msvc`; test Windows/Linux chạy trên GitHub (`test.yml`) khi đẩy `main` hoặc `trial/*`.
- `.gitignore` chung của máy bỏ qua `scripts/*` và `CHANGELOG.md`: file mới ở đó phải `git add -f`.
- Cửa sổ Zerux bị app khác che thì ảnh chụp và cây accessibility ra trắng (WebKit ngừng vẽ), không phải lỗi. Xem log WebKit `window occluded` trước khi đi sửa.
- Viền focus: WebKit coi mọi focus sau khi bấm phím bất kỳ (cả Esc) là `:focus-visible`, và không focus nút khi bấm chuột. Dùng lớp `focus-visible:` / `has-focus-visible:` hoặc `hasKeyboardFocus` (`ui/apps/web/src/lib/keyboardFocus.ts`), không viết `:focus-visible` thô.
<!-- ctx-pack:end -->
