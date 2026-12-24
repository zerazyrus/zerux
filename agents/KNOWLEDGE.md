# Kiến thức thiết kế

Đọc khi sửa server, agent, terminal, git hoặc vỏ app. Đường dẫn không ghi gốc là trong `crates/server/src/`.

## Giao thức giao diện ↔ server
- WS `/ws?frameParts=1&ackWindow=4`, mỗi frame là một JSON kiểu Effect RPC (`rpc.rs`, `crates/protocol`).
- Chống tràn: tối đa 8 chunk chưa Ack; stream terminal thêm giới hạn 64 KB. Frame trên 48 KB được cắt phần. Rảnh 20 giây thì server gửi `Pong`.
- Struct Rust viết tay, không sinh từ schema (`typify` không đọc được). Test so mọi phản hồi với `rpc.json`, nên method mới phải có test gọi nó.
- Giao diện gửi lại lệnh cùng `commandId` khi mất phản hồi: server phải nhớ biên nhận và trả đúng kết quả cũ.
- `defaults.json` là mặc định của cài đặt và phím tắt; `settings.json`, `keybindings.json` chỉ lưu phần khác mặc định.

## Thread
- Xoá thread là xoá hẳn: `checkpoints::deleted` đóng terminal và preview, bỏ ref, rồi `Threads::purge` chỉ để lại một dòng "Deleted thread" (`threads.purged = 1`). Thread phụ và subagent xoá theo. Thread nguồn giữ nội dung khi còn nhánh sống tách từ nó hoặc còn chờ gộp về; `finish_deletions` dọn nốt lúc khởi động. Phiên của CLI agent không bị đụng tới.
- SQLite: bảng sự kiện (mỗi sự kiện mang cả bản ghi sau khi đổi) + một projection JSON cho mỗi thread. Nối lại bằng `afterSequence`.
- Dừng thì giữ hàng đợi tới khi bấm tiếp tục. Tách/gộp nhánh kể lại lịch sử cho agent trong `<thread_context>`, 32 KB cuối (`handoff.rs`).

## Agent
- Codex: một tiến trình `codex app-server` dùng chung cho mọi thread, JSON-RPC qua stdio, mở lại bằng `thread/resume`, hoàn tác bằng `thread/revert`.
- Claude: nói stream-json thẳng với CLI `claude`, mỗi lượt một tiến trình (`--session-id`, rồi `--resume`), hoàn tác bằng `--resume-session-at`. Sau lần dùng cuối của ứng dụng MCP, tiến trình chỉ được giữ 5 phút.
- Antigravity: `agy acp`, mặc định tắt. `agy` ghi vào `$TMPDIR` không hỏi quyền, nên thử xin quyền phải dùng repo nằm ngoài đó. Agent ACP không chạy được ứng dụng MCP trong chat.
- OMP: `omp acp`, mặc định tắt; phần riêng ở `acp/omp.rs`. Đăng nhập là `omp auth-broker login` trong terminal của Settings. OMP đổi model theo chế độ, nên luôn đặt chế độ trước rồi mới đặt model.
- CloudGO AI Gateway (`acp/cloudgo.rs`): hỏi key, thử key, chạy ckit cài đặt rồi nạp key vào OMP; có ckit thì nút Update chạy `ckit up` thay `omp update`. Địa chỉ gateway do người dùng nhập, không ghi vào repo. Quota đọc ở `/claude/v1/quota` bằng key lấy từ `omp auth export`, đọc lại sau mỗi lượt; `providerIds` giới hạn nó vào model của gateway.
- Thử cài ckit với `HOME` tạm vẫn đụng Homebrew thật (`brew install gh`): để `/opt/homebrew/bin` trong PATH.
- Agent nhận công cụ của app qua máy chủ MCP `zerux` ở `/mcp`, mỗi thread một mã (`app_tools/`). Không có MCP gateway: agent tự đăng nhập máy chủ MCP của nó.
- Giá trị bí mật để ngoài `settings.json`; khoá dán vào chat cất ra file riêng, agent chỉ nhận tên và đường dẫn (`secret_requests.rs`).

## File, terminal, git
- Tìm file và nội dung đi cây thư mục mỗi lần, không giữ chỉ mục trong RAM (repo 41-49 nghìn file: tên 80-95 ms, nội dung dưới 1 giây).
- Terminal giữ 1 MiB lịch sử. Lịch sử phải bỏ các câu hỏi (DA, DSR, OSC màu...) để phát lại không sinh câu trả lời (`terminal/history.rs`).
- Git đọc lại 3 giây một lần, chỉ khi có người xem. Checkpoint nằm ở ref ẩn `refs/zerux/checkpoints/<thread>/<lượt>/{start,end}`, dùng index riêng nên không đụng phần đang stage.
- Hoàn tác: agent trước, file sau; chỉ khôi phục file khi worktree là của riêng thread. PR/MR đi qua `gh`/`glab` trên máy.

## Vỏ app
- Chỉ trang của server trong app gọi được lệnh Tauri. Nút đóng chỉ ẩn cửa sổ, agent vẫn chạy.
- CPU khi để yên 0,5-0,7% một nhân nhờ `keep_caret_steady` (`app/src/main.rs`): WebKit vẽ con trỏ nhấp nháy theo từng khung hình, bỏ hàm này là lên lại 5,6%.
- Trình duyệt trong app gửi chuột/phím bằng script, nên trang chỉ nhận `isTrusted` không phản ứng.

## Đã làm
- Chat: hàng đợi, chen ngang, dừng, câu hỏi của agent, xin quyền, kế hoạch, ghim, tạm ẩn, nhóm, tách/gộp nhánh, tìm trong thread, file đính kèm, `/goal`, `/compact`, agent con.
- Agent: Codex, Claude, Antigravity, OMP và ACP Registry; đăng nhập, cài/cập nhật CLI, nhiều instance, hạn mức, tự chạy tiếp khi hết hạn mức hoặc sau khởi động lại, nhập phiên cũ.
- Dự án: worktree cho mỗi thread, dự án nhiều repo, clone, tạo mới, xem/sửa/tìm file, mở bằng trình sửa ngoài.
- Git: diff từng lượt, commit, push, mở PR/MR, hoàn tác. Terminal: chia đôi, giữ lịch sử.
- MCP: khai báo máy chủ, bật/tắt, ứng dụng trong chat, công cụ của app cho agent. Trình duyệt trong app, nhập cookie. Việc định kỳ và webhook.
- App: menu, thông báo, tự cập nhật (đã thử thật 0.2.0 lên 0.2.1), lệnh `zerux [thư mục]`, thống kê dùng, chẩn đoán, dọn dữ liệu.

## Chưa làm
- PMS và SFTP. Giảm RAM về mức đã chốt.
- Notarize; bản cho Windows, Linux và Mac Intel.
- Lệnh terminal khác ngoài mở thư mục (tạo thread, quản lý dự án, chạy riêng server).
- Trình duyệt mặc định, theme bằng file, chính sách quản trị: chờ quyết.
- Nhỏ: theo dõi file thay đổi (hiện hỏi lại 3 giây một lần), tìm tên file có dấu lưu dạng tách dấu, hạn mức của Antigravity.

## Cố ý không làm
- Danh sách pull request/issue, cloud, giọng nói, nối nhiều máy, điện thoại, MCP gateway, Review guides.
- Khối telemetry trong Diagnostics, prompt qua link web.

## Chưa thử thật
- Một lượt chat với tài khoản Codex và Claude thật; mới chạy với CLI giả.
- Thông báo macOS sau khi người dùng bấm Allow.
- Tạo PR/MR thật từ app, nút "Revert files too", giữ ⌘Q bằng bàn phím thật, kéo thả file từ Finder.
