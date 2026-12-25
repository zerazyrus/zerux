# STATE - in-flight work
Updated: 2026-12-25 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Zerux công khai trên GitHub, phát hành ngay trong repo này, chạy ổn với cả Codex, Claude và Antigravity.

## Checklist
- [x] Đủ các tính năng đã chốt cho bản đầu; repo công khai, chỉ mang tên Zerux
- [x] Chạy trên Windows, Linux và Mac Intel (0.3.0); GitHub build, ký, đăng cả ba hệ (0.3.1)
- [x] Lưu và đổi nhiều tài khoản Antigravity (`9d8e645`, `2fa6871`), đã đẩy `main`
- [ ] Phát hành phần trên (đề nghị 0.4.0)
- [ ] Chạy thật với tài khoản Codex và Claude

## Current
- Bản phát hành mới nhất: 0.3.1 (25/12/2026). Không có code dở; mọi thứ đã ở `origin/main`.
- Tài khoản Antigravity: máy anh đang cài bản build tại chỗ từ `2fa6871` (vẫn ghi 0.3.1), anh xem và thấy có vẻ ổn. Test server, test giao diện và `cargo xwin check` đều qua.
- Chưa có xác nhận riêng cho việc Add account bằng tài khoản Google thứ hai rồi Select qua lại. Chưa thử keyring trên Windows và Linux thật.

## Next
1. Khi anh bảo phát hành: đổi `## Unreleased` trong `CHANGELOG.md` thành `## 0.4.0`, nâng số bản, rồi làm theo `RELEASING.md`.
2. Có máy Windows/Linux thật: cài bản mới nhất, chạy một agent, đổi tài khoản Antigravity, thử khay hệ thống, bấm thông báo, tự cập nhật.
3. Có tài khoản Codex/Claude: bật agent trong Settings > Providers, chạy thật mỗi bên một thread có sửa file, xin quyền, dừng giữa chừng; rồi ứng dụng MCP, `/goal`, `/compact`. Lỗi thì sửa trong `crates/server/src` và thêm vào test agent giả.
4. Chưa có tài khoản: hỏi anh chọn giữa giảm RAM/CPU (số đo ở `AGENTS.md`, `agents/KNOWLEDGE.md`) và thêm PMS/SFTP.
5. Để sau: Developer ID + notarize (hiện người tải phải bấm Open Anyway), trình duyệt mặc định, theme bằng file, chính sách quản trị.

## Blockers / open questions
- Chờ anh bảo phát hành và chốt số bản.
- Chờ anh dùng thử: thread giữ như giao diện gốc (Settled, Archive). Màn History (gom mọi thread, khôi phục, tự Archive) chỉ làm khi anh bảo.
- Chưa có tài khoản Codex/Claude để thử.
- Lấy bản cập nhật của giao diện gốc cần hai script đổi tên, chỉ có trên máy anh (`../zerux-upstream/`).
